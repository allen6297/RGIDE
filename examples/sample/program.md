# RoseGold program

These blocks form one program. Run all executes both. Run on the second block needs `greet` from the first, so use Run all for this file.

```rg
fn greet(): Void {
    print("hello from a RoseGold block");
}
```

```rosegold
fn main(): Int {
    greet();
    print("both RoseGold blocks ran");
    return 0;
}
```
