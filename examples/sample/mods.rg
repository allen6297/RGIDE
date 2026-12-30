// Brace modules share a color by name. `mod mods;` is not colored.
mod mods;

mod util {
    fn greet(name: String): String {
        return "hello " + name;
    }
}

mod math {
    fn add(a: Int, b: Int): Int {
        return a + b;
    }

    mod inner {
        fn twice(n: Int): Int {
            return n + n;
        }
    }
}

mod util {
    fn shout(name: String): String {
        return greet(name) + "!";
    }
}
