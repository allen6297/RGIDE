// Nested sample project for the RGIDE file tree.
// Folder modules live at src/hello, src/math/add, and src/util/greet.
mod main;

import src.hello;
import src.math.add;
import src.util.greet;

fn main(): Int {
    print(hello.banner());
    print(add.sum(2, 3));
    print(greet.greet("RGIDE"));
    return 0;
}
