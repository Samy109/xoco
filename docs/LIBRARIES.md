# Libraries

Xoco programs can use libraries written in Rust, C, C++ or Xoco itself.
**A program that uses a library contains only Xoco code**, whatever the library is made of.

```
xoco add regex
```

```
import regex

function main() {
    val dates = try { Regex("[0-9]+-[0-9]+") } catch (e) { panic(e) }
    println(dates.isMatch("12-24"))
}
```

## Using one

| Command | What it does |
|---|---|
| `xoco add regex` | gets a library from crates.io, the place where Rust libraries are kept |
| `xoco add regex 1.12` | the same, in this version |
| `xoco add uuid with v4` | the same, with a part that is normally turned off |
| `xoco add folder/of/a/library` | takes a library from a folder: one made for Xoco, or a Rust project |
| `xoco add https://.../library.git` | the same, with Git |
| `xoco add header.h` | starts a library from the simple functions of a C header |
| `xoco libraries` | shows the ones this project has |
| `xoco remove regex` | takes one out |

A library is a folder in `libraries/`, next to your program. Open `libraries/regex/regex.xoco` to see
everything it offers. Keep the folder with your project: then it works the same everywhere. In the
IDE, the *Libraries* window does all of this with a click.

If two libraries have the same name for something, say which one you mean: `semver.Version("1.2.0")`.

**Libraries are other people's code.** They run with the same rights as your program, and some run a
piece of themselves while they are being built. Add only the ones you trust.

### Things from outside

A library can have two kinds of classes:

- A `native data class` is a **value**, such as a date or an address. It works like your own data
  classes: it is copied if nothing in it can change, and moved otherwise.
- A `native class` is a **thing outside your program**, such as a database or a window. It works like
  `Shared` and `Channel`: every copy means the same thing, two tasks can use it safely, and it is
  closed when the last one is gone.

What can go wrong is `throws String`, as with `readFile`, unless the library has its own errors. When
a library stops by itself, the message says which one and which line of yours called it.

### What gets translated by itself

`xoco add` reads the description of a Rust library and writes the Xoco side of it. A function is
offered if everything it takes and gives has a place in Xoco:

| Rust | Xoco |
|---|---|
| `i8` ... `u128`, `usize` | `Int`. A number that does not fit stops the program, as overflow does |
| `f32`, `f64` | `Float` |
| `&str`, `String`, `Path`, `AsRef<str>`, `Into<String>` ... | `String` |
| `Vec<T>`, `&[T]`, `[T; 4]`, iterators over plain values | `List<T>` |
| `Option<T>`, `HashMap`, `HashSet`, tuples | `T?`, `Map`, `Set`, tuples |
| `Result<T, E>` | `T`, and `throws String` |
| `Fn(A) -> B` | `(A) -> B` |
| `Type::new(...)` | the constructor `Type(...)` |
| `parse` of text (`FromStr`), `From<T>` | `Type.parse(text)`, `Type.from(x)` |
| `Ord`, and the operators `+ - * / %` | `compareTo`, `plus`, `minus`, `times`, `div`, `rem` |
| functions added to text, such as `"aB".to_snake_case()` | `toSnakeCase("aB")` |
| `enum` | `enum`, so `when` has to cover its cases |
| a type that lends a part of something, such as `Match<'_>` | a data class with a copy of what it can tell |
| `snake_case` | `camelCase` |

What does not fit is left out, and listed at the end of the file with the reason: mostly functions
with type parameters of their own that nothing picks, macros, and everything `unsafe`. A library whose main
functions are like that needs a few lines written by hand, as below.

## Making one

```
libraries/counting/
    library.toml        what it is made of
    counting.xoco       what it offers
    counting.rs         how it does that: one of .rs, .c or .cpp, or none
```

`counting.xoco` is a normal Xoco file, so it can also hold functions and classes written in Xoco.
`native` says that the body is in the other file:

```
data class Word(val text: String, val times: Int)

native function words(text: String): List<Word>

native class Counter {
    native constructor(start: Int) throws String
    native function add(by: Int): Int
    native static function biggest(): Int
}
```

### In Rust

```toml
# library.toml
[dependencies]          # as in Cargo.toml
regex = "1"
```

```rust
// counting.rs: plain Rust. Xoco translates what goes in and out.
pub struct Counter(i64);

pub fn words(text: &str) -> Vec<Word> {
    vec![Word::new(text, 1usize)]
}
pub fn Counter_new(start: i64) -> Result<Counter, String> { Ok(Counter(start)) }
pub fn Counter_add(this: &mut Counter, by: i64) -> i64 { this.0 += by; this.0 }
pub fn Counter_biggest() -> i64 { i64::MAX }
```

- A function of a class is called `Class_function`, and gets the object as `this`.
- Classes of the `.xoco` file that are not native are made with `Word::new(...)`, the cases of an
  enum with `Problem::NotFound(...)`.
- A `native data class` needs `Clone`. It is compared with `PartialEq` and shown with `Display` or
  `Debug` when it has those.
- A `native class` needs `Send`.

### From a C header

`xoco add tools.h` writes a first version of `tools.xoco` and `tools.c` for all functions of the
header that take and give numbers and texts. Say in `library.toml` which files or finished libraries
belong to it, and add the rest by hand.

### In C

```toml
[native]
sources = ["counting.c"]        # this one can be left out: a file with the library's name is found
include = ["include"]
link = ["sqlite3"]              # libraries that are already on the computer
search = ["lib"]                # where to look for them
define = ["FAST=1"]
```

Xoco writes `counting.h` from the `.xoco` file. Your part is to fill in the functions in it:

```c
#include "counting.h"

struct Counter { int64_t n; };

Counter *Counter_new(int64_t start, xoco_out *out) {
    if (start < 0) { xoco_fail(out, "a counter starts at 0 or more"); return NULL; }
    Counter *self = malloc(sizeof *self);
    self->n = start;
    return self;
}
int64_t Counter_add(Counter *self, int64_t by) { return self->n += by; }
void Counter_free(Counter *self) { free(self); }

void counting_words(const char *text, xoco_out *out) {
    xoco_text(out, text);       // the first field of the first Word
    xoco_int(out, 1);           // its second field
}
```

A function that belongs to no class has the library's name in front: `counting_words`. In C++ too.

Numbers come back with `return`. Texts, lists, `null` and data classes are handed over one value
after the other: `xoco_text(out, ...)`, `xoco_int(out, ...)`, `xoco_null(out)`. Xoco copies them at
once, so C keeps what it had.

### In C++

The same `.xoco` file, with the types of C++: `std::string`, `std::vector`, `std::optional`. Every
exception becomes an error in Xoco.

```cpp
#include "counting.hpp"

struct Counter { int64_t n; ~Counter() {} };

std::unique_ptr<Counter> Counter_new(int64_t start) {
    if (start < 0) throw std::runtime_error("a counter starts at 0 or more");
    return std::make_unique<Counter>(Counter{start});
}
int64_t Counter_add(Counter &self, int64_t by) { return self.n += by; }
```

### The promise

Xoco proves that your own code is safe. It cannot look inside C and C++, nor inside `unsafe` Rust: a
mistake there can still crash a program. So the part between Xoco and the library copies every text
and list, checks every number, keeps two tasks from using one thing at the same time, and closes it
exactly once. What is left to trust is the library itself.

## How it works

```
your.xoco ─┐
           ├─ check ─ own ─ codegen ─ rustc ─ program
regex.xoco ┘                  │         │
regex.rs, .c or .cpp ─────────┘    the library, built once by cargo
```

- `import regex` looks for `regex.xoco` next to the file, then for `libraries/regex/regex.xoco`.
- A native function becomes a small Rust function that translates and calls the other side, so the
  rest of the compiler sees no difference. The IDE does not either.
- Libraries are built once, by `cargo`, in the cache folder. Programs are still built by `rustc`
  directly: 0.76 s against 0.67 s without a library, for a small one with `regex`.
- `xoco add` reads what `rustdoc` says about a library, and saves the result as a file. So a project
  that has the file does not depend on that step.

### Left out

- Java and other languages that bring their own garbage collector.
- Threads that a library insists on, such as the first thread for windows on a Mac.
- `async` functions of Rust: use the blocking version that most libraries have.
- Macros of Rust: they make new code out of code, so there is nothing to call.
