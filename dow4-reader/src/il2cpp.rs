//! Thin binding to the IL2CPP runtime API exported by GameAssembly.dll.
//!
//! Only exported functions are used (resolved with GetProcAddress), so nothing
//! here depends on the internal layout of Il2CppClass / FieldInfo, which
//! changes between Unity versions (DoW4 = Unity 6000.3, metadata v39).
//! Same approach as Perfare's Zygisk-Il2CppDumper runtime dumper.

use std::ffi::{CStr, c_char, c_void};

use hudhook::windows::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
use hudhook::windows::core::{PCSTR, s};

pub type P = *mut c_void;

macro_rules! api {
    ($( $field:ident : fn($($arg:ty),*) $(-> $ret:ty)? ;)*) => {
        #[allow(non_snake_case, dead_code)]
        pub struct Api {
            pub base: usize,
            $( pub $field: unsafe extern "C" fn($($arg),*) $(-> $ret)?, )*
        }

        impl Api {
            pub fn resolve() -> Result<Api, String> {
                unsafe {
                    let h = GetModuleHandleA(s!("GameAssembly.dll"))
                        .map_err(|e| format!("GameAssembly.dll not loaded: {e}"))?;
                    Ok(Api {
                        base: h.0 as usize,
                        $( $field: {
                            let name = concat!("il2cpp_", stringify!($field), "\0");
                            let p = GetProcAddress(h, PCSTR(name.as_ptr()))
                                .ok_or_else(|| format!("missing export {}", name.trim_end_matches('\0')))?;
                            std::mem::transmute::<_, unsafe extern "C" fn($($arg),*) $(-> $ret)?>(p)
                        }, )*
                    })
                }
            }
        }
    };
}

api! {
    domain_get: fn() -> P;
    domain_get_assemblies: fn(P, *mut usize) -> *const P;
    thread_attach: fn(P) -> P;
    thread_detach: fn(P);
    assembly_get_image: fn(P) -> P;
    image_get_name: fn(P) -> *const c_char;
    image_get_class_count: fn(P) -> usize;
    image_get_class: fn(P, usize) -> P;
    class_get_name: fn(P) -> *const c_char;
    class_get_namespace: fn(P) -> *const c_char;
    class_get_parent: fn(P) -> P;
    class_get_declaring_type: fn(P) -> P;
    class_get_image: fn(P) -> P;
    class_get_fields: fn(P, *mut P) -> P;
    class_get_methods: fn(P, *mut P) -> P;
    class_get_static_field_data: fn(P) -> P;
    class_is_valuetype: fn(P) -> bool;
    class_is_enum: fn(P) -> bool;
    class_is_interface: fn(P) -> bool;
    class_is_inited: fn(P) -> bool;
    class_enum_basetype: fn(P) -> P;
    class_from_type: fn(P) -> P;
    class_value_size: fn(P, *mut u32) -> i32;
    class_instance_size: fn(P) -> i32;
    class_get_element_class: fn(P) -> P;
    class_array_element_size: fn(P) -> i32;
    field_static_get_value: fn(P, *mut std::ffi::c_void);
    field_get_name: fn(P) -> *const c_char;
    field_get_type: fn(P) -> P;
    field_get_offset: fn(P) -> usize;
    field_get_flags: fn(P) -> i32;
    type_get_type: fn(P) -> i32;
    type_get_name: fn(P) -> *mut c_char;
    method_get_name: fn(P) -> *const c_char;
    method_get_flags: fn(P, *mut u32) -> u32;
    method_get_param_count: fn(P) -> u32;
    method_get_param: fn(P, u32) -> P;
    method_get_param_name: fn(P, u32) -> *const c_char;
    method_get_return_type: fn(P) -> P;
    object_header_size: fn() -> u32;
    array_object_header_size: fn() -> u32;
    offset_of_array_length_in_array_object_header: fn() -> u32;
    free: fn(P);
    object_new: fn(P) -> P;
    string_new: fn(*const c_char) -> P;
    runtime_invoke: fn(P, P, *mut *mut c_void, *mut P) -> P;
    class_get_method_from_name: fn(P, *const c_char, i32) -> P;
    is_vm_thread: fn() -> bool;
}

// SAFETY: plain function pointers into GameAssembly.dll; the runtime itself is thread-safe
// for the metadata getters we call.
unsafe impl Send for Api {}
unsafe impl Sync for Api {}

pub fn cstr(p: *const c_char) -> String {
    if p.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
}

impl Api {
    /// il2cpp_type_get_name returns a heap string we must free with il2cpp_free.
    pub fn type_name(&self, ty: P) -> String {
        if ty.is_null() {
            return "?".into();
        }
        unsafe {
            let p = (self.type_get_name)(ty);
            let s = cstr(p);
            if !p.is_null() {
                (self.free)(p as P);
            }
            s
        }
    }
}

// Il2CppTypeEnum (stable across IL2CPP versions; mirrors ECMA-335 ELEMENT_TYPE_*).
pub mod ty {
    pub const BOOLEAN: i32 = 0x02;
    pub const CHAR: i32 = 0x03;
    pub const I1: i32 = 0x04;
    pub const U1: i32 = 0x05;
    pub const I2: i32 = 0x06;
    pub const U2: i32 = 0x07;
    pub const I4: i32 = 0x08;
    pub const U4: i32 = 0x09;
    pub const I8: i32 = 0x0a;
    pub const U8: i32 = 0x0b;
    pub const R4: i32 = 0x0c;
    pub const R8: i32 = 0x0d;
    pub const STRING: i32 = 0x0e;
    pub const PTR: i32 = 0x0f;
    pub const VALUETYPE: i32 = 0x11;
    pub const CLASS: i32 = 0x12;
    pub const VAR: i32 = 0x13;
    pub const ARRAY: i32 = 0x14;
    pub const GENERICINST: i32 = 0x15;
    pub const I: i32 = 0x18;
    pub const U: i32 = 0x19;
    pub const FNPTR: i32 = 0x1b;
    pub const OBJECT: i32 = 0x1c;
    pub const SZARRAY: i32 = 0x1d;
    pub const MVAR: i32 = 0x1e;
}

// FieldAttributes / MethodAttributes flags we care about.
pub const FIELD_STATIC: i32 = 0x10;
pub const FIELD_LITERAL: i32 = 0x40;
pub const METHOD_STATIC: u32 = 0x10;
