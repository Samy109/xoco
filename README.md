# Xoco

A small, safe programming language that compiles to native programs. The name comes from the
old Mexican root of the word "chocolate": Java is coffee, Xoco is chocolate.

- **Safe like Rust:** no null crashes, no data races, no use of values that are gone, and `when`
  must cover every case. No garbage collector.
- **Structured like Java:** classes with inheritance, interfaces, enums, overloading,
  `private`, `throws`. Write `function size(): Int` or `int size()`, `println(x)` or
  `System.out.println(x);`, as you like. Where the languages disagree, Java wins.
- **Quick to write like Python:** scripts, comprehensions, slices, no semicolons.
- **Sweet like Kotlin:** `val`, `?.`, `?:`, string templates, lambdas, data classes,
  `sealed` classes, properties, `by lazy`, delegation.
- **Fast like C:** a native program, compiled ahead of time. In six small tests it took between 0.3 and
  1.6 times as long as the same program in C ([the numbers](docs/DESIGN.md#how-fast-it-is)).
- **Windows, 2D and 3D built in:** `import ui` brings windows with buttons, fields and charts, drawings and
  games, and 3D worlds with light and shadows.
- **Not alone:** programs can use libraries written in Rust, C and C++, with plain Xoco code.

```xoco
data class Player(name: String, score: Int)

function main() {
    val players = [Player("Ann", 30), Player("Bob", 45)]
    val best = players.maxBy { it.score }
    println("Winner: ${best?.name ?: "nobody"}")
}
```
```text
Winner: Bob
```

Mistakes are explained, with a way to fix them:

```text
error[needs-mutate]: `grow` changes `xs`, so the call has to say so
 --> game.xoco:4:10
  |
4 |     grow(xs)
  |          ^^
  = help: write `mutate` before the argument
```

## Windows and 3D

```
import ui

function main() {
    val w = World("Hello, 3D")
    w.ground(20, 20, "seagreen")
    val cube = w.box(1, 1, 1, "tomato")
    cube.moveTo(0, 1, 0)
    while (w.frame()) cube.turn(0, 1, 0)
}
```

More in [chapter 15](docs/LEARN.md#15-windows-drawings-and-3d) of the guide.

## Libraries

```
xoco add regex
```

```
import regex

function main() {
    val numbers = try { Regex("[0-9]+") } catch (e) { panic(e) }
    for (m in numbers.findIter("3 cats and 12 dogs")) println(m.asStr)
}
```

`xoco add` reads what a Rust library offers and writes the Xoco side of it: its types become classes
and enums, its `Result` becomes `throws`, its `Option` becomes `?`. It works from crates.io, a folder
or Git, and starts C libraries from their header. What does not fit is listed, with the reason.
More in [Libraries](docs/LIBRARIES.md).

## Use it

You need [Rust](https://rustup.rs) 1.98 or newer, because Xoco turns programs into Rust and lets the Rust compiler
finish them. That also means that every program is checked a second time, by Rust's borrow checker.

```
cargo install --git https://github.com/Samy109/xoco --tag v1.0.0

xoco new hello              # write a first program
xoco hello.xoco             # run it
xoco build hello.xoco       # make hello.exe
xoco check hello.xoco       # only look for mistakes
xoco test                   # run the tests of this folder
xoco format                 # tidy all files of this folder
xoco add regex              # get a library
```

There is an IDE for it too, with completion, refactoring, a debugger and a course for beginners:
[xoco-ide](https://github.com/Samy109/xoco-ide).

## Read more

- [Learn Xoco](docs/LEARN.md): from zero, in small steps
- [Libraries](docs/LIBRARIES.md): using them, and making your own in Xoco, Rust, C or C++
- [Language design](docs/DESIGN.md): the exact rules and the reasons
- [Examples](examples/)

## Where it stands

This is 1.0.0. The language is complete as planned, and programs written for it should keep working. It is
young, though, and not yet used for anything big. Most of the code was written with an AI
assistant (Claude), directed by one person. The limits we know of are at the end of
[Language design](docs/DESIGN.md).

## Work on it

`cargo build --release` makes the compiler, which has no dependencies.
[notes](notes/) has two small tools that look for crashes.

## License

[MIT](LICENSE)
