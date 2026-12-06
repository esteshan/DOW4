# Throwaway read-only helper: print the object pointers in a managed reference array.
# usage: python -I readarr.py PID ARRAY_ADDR_HEX [MAX]
import ctypes, struct, sys
pid, arr = int(sys.argv[1]), int(sys.argv[2], 16)
mx = int(sys.argv[3]) if len(sys.argv) > 3 else 400
k = ctypes.windll.kernel32
h = k.OpenProcess(0x10, False, pid)
def rd(a, n):
    b = ctypes.create_string_buffer(n); r = ctypes.c_size_t()
    if not k.ReadProcessMemory(h, ctypes.c_void_p(a), b, n, ctypes.byref(r)): return None
    return b.raw
ln = struct.unpack('<Q', rd(arr + 0x18, 8))[0]
n = min(ln, mx)
raw = rd(arr + 0x20, 8 * n)
for i in range(n):
    p = struct.unpack_from('<Q', raw, 8 * i)[0]
    print(i, hex(p))
k.CloseHandle(h)
