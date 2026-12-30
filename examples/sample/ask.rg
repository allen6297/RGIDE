// Interactive sample: type a name in the RGIDE terminal.
mod ask;

import io;

fn main(): Int {
    print("What is your name?");
    var name = try io.read_line();
    if name == null {
        print("No input.");
        return 1;
    }
    print("hello " + name);
    return 0;
}
