extern c "c_add.dll" "c_add" fn c_add(a: Int, b: Int): Int;
extern cpp "cpp_add.dll" "cpp_add" fn cpp_add(a: Int, b: Int): Int;
extern rust "rust_add.dll" "rust_add" fn rust_add(a: Int, b: Int): Int;
extern lua "add.lua" "add" fn lua_add(a: Int, b: Int): Int;

fn main(): Int {
    print(c_add(2, 3));
    return 0;
}
