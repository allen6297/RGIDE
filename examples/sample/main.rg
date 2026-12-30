// Nested sample project for the RGIDE file tree.
mod main;

import src.hello;
import src.math.add;

fn main(): Int {
    print(hello.banner());
    print(add.sum(2, 3));
    return 0;
}
