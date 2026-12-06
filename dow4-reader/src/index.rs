//! Class/field/method index built once on the worker thread (which is attached
//! to the IL2CPP domain). The render thread only reads this cache.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::sync::Arc;

use crate::il2cpp::{Api, FIELD_LITERAL, FIELD_STATIC, METHOD_STATIC, P, cstr, ty};
use crate::mem;

/// How to decode a field's storage.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Bool,
    Char,
    I1,
    U1,
    I2,
    U2,
    I4,
    U4,
    I8,
    U8,
    R4,
    R8,
    NInt,
    NUInt,
    Ptr,
    Str,
    /// Reference to a managed object (class, object, generic class inst).
    Obj,
    /// Managed array reference.
    Array,
    /// Inline struct: size in bytes and the struct's Il2CppClass*.
    Value(u32, usize),
    /// Enum: underlying integer size in bytes, signedness, and the enum's Il2CppClass*.
    Enum(u8, bool, usize),
    /// Generic parameter (T) or anything else we can't size.
    Unknown,
}

impl Kind {
    /// Integer kinds as (size, signed); used for enum underlying types.
    fn int_layout(self) -> Option<(u8, bool)> {
        Some(match self {
            Kind::Bool | Kind::U1 => (1, false),
            Kind::I1 => (1, true),
            Kind::I2 => (2, true),
            Kind::U2 | Kind::Char => (2, false),
            Kind::I4 => (4, true),
            Kind::U4 => (4, false),
            Kind::I8 => (8, true),
            Kind::U8 => (8, false),
            _ => return None,
        })
    }
}

/// Read an integer of the given layout, sign- or zero-extended to i64.
pub fn read_int(addr: usize, size: u8, signed: bool) -> Option<i64> {
    Some(match (size, signed) {
        (1, true) => mem::read::<i8>(addr)? as i64,
        (1, false) => mem::read::<u8>(addr)? as i64,
        (2, true) => mem::read::<i16>(addr)? as i64,
        (2, false) => mem::read::<u16>(addr)? as i64,
        (4, true) => mem::read::<i32>(addr)? as i64,
        (4, false) => mem::read::<u32>(addr)? as i64,
        _ => mem::read::<i64>(addr)?,
    })
}

#[derive(Clone, Debug)]
pub struct Field {
    /// FieldInfo* (needed to fetch enum literal values lazily).
    pub ptr: usize,
    pub name: String,
    pub type_name: String,
    pub offset: usize,
    pub is_static: bool,
    pub is_const: bool,
    pub is_thread_static: bool,
    pub kind: Kind,
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct Method {
    pub name: String,
    pub signature: String,
    pub rva: Option<usize>,
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct Class {
    pub ptr: usize,
    pub namespace: String,
    pub name: String,
    pub full_name: String,
    pub image: String,
    pub parent: usize,
    pub parent_name: String,
    pub is_valuetype: bool,
    pub is_enum: bool,
    pub is_interface: bool,
    pub instance_size: i32,
    pub fields: Vec<Field>,
    pub methods: Vec<Method>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Layout {
    pub object_header: usize,
    pub array_header: usize,
    pub array_length_offset: usize,
}

pub struct Index {
    pub classes: Vec<Arc<Class>>,
    pub by_ptr: HashMap<usize, usize>,
    pub images: Vec<(String, usize)>,
    pub image_ptrs: HashSet<usize>,
    pub layout: Layout,
    pub ga_base: usize,
    pub ga_size: usize,
    pub build_ms: u128,
}

const THREAD_STATIC_OFFSET: usize = usize::MAX; // il2cpp uses (size_t)-1

fn kind_of(api: &Api, t: P) -> Kind {
    let tt = unsafe { (api.type_get_type)(t) };
    match tt {
        ty::BOOLEAN => Kind::Bool,
        ty::CHAR => Kind::Char,
        ty::I1 => Kind::I1,
        ty::U1 => Kind::U1,
        ty::I2 => Kind::I2,
        ty::U2 => Kind::U2,
        ty::I4 => Kind::I4,
        ty::U4 => Kind::U4,
        ty::I8 => Kind::I8,
        ty::U8 => Kind::U8,
        ty::R4 => Kind::R4,
        ty::R8 => Kind::R8,
        ty::I => Kind::NInt,
        ty::U => Kind::NUInt,
        ty::PTR | ty::FNPTR => Kind::Ptr,
        ty::STRING => Kind::Str,
        ty::CLASS | ty::OBJECT => Kind::Obj,
        ty::ARRAY | ty::SZARRAY => Kind::Array,
        // Generic instances are left undecoded for now: resolving them would force the
        // runtime to inflate/lay out generic types, which plain dumpers don't do.
        // The UI still offers "inspect" on the raw pointer (validated before use).
        ty::GENERICINST => Kind::Unknown,
        ty::VALUETYPE => unsafe {
            let k = (api.class_from_type)(t);
            if k.is_null() {
                return Kind::Unknown;
            }
            if !(api.class_is_valuetype)(k) {
                return Kind::Obj;
            }
            if (api.class_is_enum)(k) {
                let bt = (api.class_enum_basetype)(k);
                if !bt.is_null() {
                    let base = kind_of(api, bt);
                    return match base.int_layout() {
                        Some((sz, signed)) => Kind::Enum(sz, signed, k as usize),
                        None => base,
                    };
                }
            }
            let mut align = 0u32;
            let sz = (api.class_value_size)(k, &mut align);
            if sz > 0 { Kind::Value(sz as u32, k as usize) } else { Kind::Unknown }
        },
        ty::VAR | ty::MVAR => Kind::Unknown,
        _ => Kind::Unknown,
    }
}

/// Describe one class. Must run on a thread attached to the IL2CPP domain.
pub fn describe_class(api: &Api, k: P, ga_base: usize, ga_size: usize) -> Class {
    unsafe {
        let name = cstr((api.class_get_name)(k));
        let namespace = cstr((api.class_get_namespace)(k));
        // Nested types: prefix the declaring type so names are unique (Outer/Inner).
        let mut full_name =
            if namespace.is_empty() { name.clone() } else { format!("{namespace}.{name}") };
        let decl = (api.class_get_declaring_type)(k);
        if !decl.is_null() {
            let dn = cstr((api.class_get_name)(decl));
            let dns = cstr((api.class_get_namespace)(decl));
            full_name = if dns.is_empty() { format!("{dn}/{name}") } else { format!("{dns}.{dn}/{name}") };
        }
        let image = {
            let img = (api.class_get_image)(k);
            if img.is_null() { String::new() } else { cstr((api.image_get_name)(img)) }
        };
        let parent = (api.class_get_parent)(k);
        let parent_name = if parent.is_null() {
            String::new()
        } else {
            let pn = cstr((api.class_get_name)(parent));
            let pns = cstr((api.class_get_namespace)(parent));
            if pns.is_empty() { pn } else { format!("{pns}.{pn}") }
        };

        let mut fields = Vec::new();
        let mut it: P = std::ptr::null_mut();
        loop {
            let f = (api.class_get_fields)(k, &mut it);
            if f.is_null() {
                break;
            }
            let flags = (api.field_get_flags)(f);
            let t = (api.field_get_type)(f);
            let offset = (api.field_get_offset)(f);
            let is_static = flags & FIELD_STATIC != 0;
            let is_const = flags & FIELD_LITERAL != 0;
            fields.push(Field {
                ptr: f as usize,
                name: cstr((api.field_get_name)(f)),
                type_name: api.type_name(t),
                offset,
                is_static,
                is_const,
                // -1 is the documented marker; also treat a high-bit offset as thread-local,
                // since some IL2CPP versions tag thread statics that way.
                is_thread_static: is_static && (offset == THREAD_STATIC_OFFSET || offset & 0x8000_0000 != 0),
                kind: if is_const { Kind::Unknown } else { kind_of(api, t) },
            });
        }

        let mut methods = Vec::new();
        let mut it: P = std::ptr::null_mut();
        loop {
            let m = (api.class_get_methods)(k, &mut it);
            if m.is_null() {
                break;
            }
            let mut iflags = 0u32;
            let flags = (api.method_get_flags)(m, &mut iflags);
            let n = (api.method_get_param_count)(m);
            let params: Vec<String> = (0..n)
                .map(|i| {
                    format!(
                        "{} {}",
                        api.type_name((api.method_get_param)(m, i)),
                        cstr((api.method_get_param_name)(m, i))
                    )
                })
                .collect();
            let ret = api.type_name((api.method_get_return_type)(m));
            let mname = cstr((api.method_get_name)(m));
            let stat = if flags & METHOD_STATIC != 0 { "static " } else { "" };
            // MethodInfo.methodPointer is the first member in every IL2CPP version; read it
            // guarded and only accept it if it points into GameAssembly.dll.
            let rva = mem::read_ptr(m as usize)
                .filter(|&p| p >= ga_base && p < ga_base + ga_size)
                .map(|p| p - ga_base);
            methods.push(Method {
                signature: format!("{stat}{ret} {mname}({})", params.join(", ")),
                name: mname,
                rva,
            });
        }

        Class {
            ptr: k as usize,
            namespace,
            name,
            full_name,
            image,
            parent: parent as usize,
            parent_name,
            is_valuetype: (api.class_is_valuetype)(k),
            is_enum: (api.class_is_enum)(k),
            is_interface: (api.class_is_interface)(k),
            instance_size: (api.class_instance_size)(k),
            fields,
            methods,
        }
    }
}

/// Walk every assembly → image → class. Must run on an attached thread.
pub fn build(api: &Api, progress: &dyn Fn(usize, usize)) -> Result<Index, String> {
    let t0 = std::time::Instant::now();
    let ga_base = api.base;
    let ga_size = mem::module_size(ga_base).ok_or("can't read GameAssembly PE header")?;
    let layout = unsafe {
        Layout {
            object_header: (api.object_header_size)() as usize,
            array_header: (api.array_object_header_size)() as usize,
            array_length_offset: (api.offset_of_array_length_in_array_object_header)() as usize,
        }
    };
    let domain = unsafe { (api.domain_get)() };
    if domain.is_null() {
        return Err("il2cpp_domain_get returned null".into());
    }
    let mut n_asm = 0usize;
    let asms = unsafe { (api.domain_get_assemblies)(domain, &mut n_asm) };
    if asms.is_null() || n_asm == 0 {
        return Err("no assemblies".into());
    }

    let mut images = Vec::new();
    let mut image_ptrs = HashSet::new();
    let mut work: Vec<(P, usize)> = Vec::new();
    crate::log!("{n_asm} assemblies");
    for i in 0..n_asm {
        unsafe {
            let a = *asms.add(i);
            let img = (api.assembly_get_image)(a);
            if img.is_null() {
                continue;
            }
            let cnt = (api.image_get_class_count)(img);
            let img_idx = images.len();
            images.push((cstr((api.image_get_name)(img)), cnt));
            image_ptrs.insert(img as usize);
            for c in 0..cnt {
                let k = (api.image_get_class)(img, c);
                if !k.is_null() {
                    work.push((k, img_idx));
                }
            }
        }
    }

    let total = work.len();
    let mut classes = Vec::with_capacity(total);
    let mut by_ptr = HashMap::with_capacity(total);
    let mut last_img = usize::MAX;
    for (i, (k, img_idx)) in work.into_iter().enumerate() {
        // File breadcrumbs: if a native fault ever kills the game mid-index, the log
        // shows the image and class we were on.
        if img_idx != last_img {
            last_img = img_idx;
            crate::log!("indexing image {} ({} classes) at {i}/{total}", images[img_idx].0, images[img_idx].1);
        }
        if i % 2000 == 0 {
            progress(i, total);
            let nm = unsafe { cstr((api.class_get_name)(k)) };
            crate::log!("indexing {i}/{total}: {nm}");
        }
        let c = describe_class(api, k, ga_base, ga_size);
        by_ptr.insert(c.ptr, classes.len());
        classes.push(Arc::new(c));
    }
    progress(total, total);

    Ok(Index {
        classes,
        by_ptr,
        images,
        image_ptrs,
        layout,
        ga_base,
        ga_size,
        build_ms: t0.elapsed().as_millis(),
    })
}

/// C#-like text dump of the whole index (similar to Il2CppDumper's dump.cs).
pub fn write_dump(index: &Index) -> String {
    let mut s = String::with_capacity(64 << 20);
    let _ = writeln!(
        s,
        "// DoW4 runtime dump — {} classes, GameAssembly base 0x{:X} size 0x{:X}",
        index.classes.len(),
        index.ga_base,
        index.ga_size
    );
    let _ = writeln!(
        s,
        "// object header 0x{:X}, array header 0x{:X}, array length @0x{:X}\n",
        index.layout.object_header, index.layout.array_header, index.layout.array_length_offset
    );
    let mut cur_image = "";
    for c in &index.classes {
        if c.image != cur_image {
            cur_image = &c.image;
            let _ = writeln!(s, "\n// ===== Image: {cur_image} =====");
        }
        let kw = if c.is_enum {
            "enum"
        } else if c.is_interface {
            "interface"
        } else if c.is_valuetype {
            "struct"
        } else {
            "class"
        };
        let parent = if c.parent_name.is_empty() { String::new() } else { format!(" : {}", c.parent_name) };
        let _ = writeln!(s, "// klass 0x{:X}  size 0x{:X}", c.ptr, c.instance_size);
        let _ = writeln!(s, "{kw} {}{parent}\n{{", c.full_name);
        for f in &c.fields {
            let off = if f.is_const {
                "const".to_string()
            } else if f.is_thread_static {
                "threadstatic".to_string()
            } else {
                format!("0x{:X}", f.offset)
            };
            let st = if f.is_static && !f.is_const { "static " } else { "" };
            let _ = writeln!(s, "    {st}{} {}; // {off}", f.type_name, f.name);
        }
        for m in &c.methods {
            match m.rva {
                Some(r) => {
                    let _ = writeln!(s, "    {}; // RVA 0x{r:X}", m.signature);
                }
                None => {
                    let _ = writeln!(s, "    {}; // abstract/generic", m.signature);
                }
            }
        }
        let _ = writeln!(s, "}}");
    }
    s
}

/// Static field storage for a class, or 0 if the class isn't initialised yet.
/// `il2cpp_class_get_static_field_data` is a plain getter (returns klass->static_fields)
/// and does not trigger class initialisation.
pub fn static_base(api: &Api, class_ptr: usize) -> usize {
    unsafe { (api.class_get_static_field_data)(class_ptr as P) as usize }
}

/// Decode a value at `addr` according to `kind`. Uses guarded reads only.
pub fn format_value(index: &Index, kind: Kind, addr: usize, class_name: &dyn Fn(usize) -> Option<String>) -> String {
    macro_rules! rd {
        ($t:ty) => {
            match mem::read::<$t>(addr) {
                Some(v) => format!("{v}"),
                None => "??".into(),
            }
        };
    }
    match kind {
        Kind::Bool => match mem::read::<u8>(addr) {
            Some(v) => (v != 0).to_string(),
            None => "??".into(),
        },
        Kind::Char => match mem::read::<u16>(addr) {
            Some(v) => format!("'{}'", char::from_u32(v as u32).unwrap_or('?')),
            None => "??".into(),
        },
        Kind::I1 => rd!(i8),
        Kind::U1 => rd!(u8),
        Kind::I2 => rd!(i16),
        Kind::U2 => rd!(u16),
        Kind::I4 => rd!(i32),
        Kind::U4 => rd!(u32),
        Kind::I8 => rd!(i64),
        Kind::U8 => rd!(u64),
        Kind::R4 => rd!(f32),
        Kind::R8 => rd!(f64),
        Kind::NInt | Kind::NUInt | Kind::Ptr => match mem::read_ptr(addr) {
            Some(v) => format!("0x{v:X}"),
            None => "??".into(),
        },
        Kind::Str => match mem::read_ptr(addr) {
            Some(0) => "null".into(),
            Some(p) => match mem::read_il2cpp_string(p, index.layout.object_header, 200) {
                Some(s) => format!("\"{s}\""),
                None => format!("0x{p:X} (bad string)"),
            },
            None => "??".into(),
        },
        Kind::Obj => match mem::read_ptr(addr) {
            Some(0) => "null".into(),
            Some(p) => {
                let cn = mem::read_ptr(p).and_then(|k| class_name(k)).unwrap_or_else(|| "?".into());
                format!("0x{p:X} <{cn}>")
            }
            None => "??".into(),
        },
        Kind::Array => match mem::read_ptr(addr) {
            Some(0) => "null".into(),
            Some(p) => {
                let len = mem::read::<usize>(p + index.layout.array_length_offset);
                match len {
                    Some(l) => format!("0x{p:X} [len {l}]"),
                    None => format!("0x{p:X} [len ??]"),
                }
            }
            None => "??".into(),
        },
        Kind::Value(sz, _) => {
            let n = (sz as usize).min(32);
            let mut b = vec![0u8; n];
            if mem::read_bytes(addr, &mut b) {
                let hex: Vec<String> = b.iter().map(|x| format!("{x:02X}")).collect();
                format!("{{{}}}{}", hex.join(" "), if sz as usize > n { " …" } else { "" })
            } else {
                "??".into()
            }
        }
        Kind::Enum(sz, signed, _) => match read_int(addr, sz, signed) {
            Some(v) => v.to_string(),
            None => "??".into(),
        },
        Kind::Unknown => match mem::read_ptr(addr) {
            Some(v) => format!("raw 0x{v:X}"),
            None => "??".into(),
        },
    }
}

#[allow(dead_code)]
pub fn is_ref_kind(k: Kind) -> bool {
    matches!(k, Kind::Obj | Kind::Array | Kind::Str)
}
