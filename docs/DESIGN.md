# Xoco language design (v1.0)

The goals, and what each one means concretely:

| Goal | What it means in Xoco |
|---|---|
| Efficiency of C | A native program, compiled ahead of time, without a garbage collector or a virtual machine |
| Classes of C++ | Classes with inheritance and generics that cost nothing while the program runs, own `+` and `[]`, objects that clean up when they go |
| Structure of Java | Braces, `abstract`, `final`, interfaces, enums, `private` / `protected`, `static`, overloading, `throws` / `try` / `catch` / `finally`, and Java's own spelling where you like it |
| Simplicity of Python | Little ceremony: scripts without `main`, comprehensions, slices, tuples, no semicolons |
| Protection of Rust | Single ownership, move checking, exclusive mutation, no null dereferences, exhaustive `when`, checked errors, checked arithmetic, no data races, errors that suggest the fix |

On top there is some sugar from Kotlin: `val` / `var`, `?.`, `?:`, `!!`, smart casts, templates, trailing
lambdas, data classes, `sealed`, `object`, properties, extension functions, named and default arguments.

**When two of them disagree, Java decides how it is written, and Rust what is allowed.** So classes are open unless they are `final`,
`private` works as in Java, and a class has one parent and many interfaces. The one exception is
garbage collection, which Xoco does not have.

## 1. The central idea: ownership without lifetimes

Rust is hard mostly because references are values: they can be stored and returned, so
they need lifetimes. In Xoco, **borrows exist only for the duration of a call, a loop
or a `when` arm**. They cannot be stored or returned, so there is no `&`, no `'a`, and
nothing to annotate except intent:

| You write | Meaning | Rust equivalent |
|---|---|---|
| `xs: List<Int>` | read it (default) | `&Vec<i64>` |
| `mutate xs: List<Int>` | change the caller's value | `&mut Vec<i64>` |
| `own xs: List<Int>` | take it for good | `Vec<i64>` |

The caller repeats `mutate` or `own`, so every mutation and hand-over is visible at the call:

```
sortInPlace(mutate scores)
archive(own scores)
println(scores)        // error[use-after-move]
```

The same three words work in `for (mutate x in xs)`, `when (own shape)`, `mutate function`, `own function`.

### Copying and moving

- **Copyable:** numbers, `Bool`, `Char`, `String` (immutable and shared), functions, and any
  `data class` or `enum` made only of `val` fields that are copyable.
- **Moved:** `List`, `Map`, `Set`, ordinary classes, interface values, anything with a `var`
  field, recursive types.

In short: *immutable things copy, mutable things move.* `x.clone()` is the explicit deep copy.

### Rules the compiler enforces

1. A moved value cannot be used until it is reassigned.
2. While something is being read (looped over, matched on), it cannot be changed.
3. One call cannot receive the same value as `mutate` and also in any other way.
4. Fields are tracked one by one: giving away `pair.a` leaves `pair.b` usable, and a field can be
   filled in again. `field.take()` moves a value out of a nullable place and leaves `null`.
5. `val` is deep: neither the variable nor anything inside it can change.
6. A borrowed value cannot be moved out of; clone it or take it as `own`.

When a choice (`?:`, `?.`, `if`, `when`) is only looked at, as in `println(a ?: b)`, nothing is
given away; the chosen value is copied.

## 2. No null surprises

`T` is never null and `T?` might be. `?.`, `?:`, `!!`, `if (x != null)`, `x == null || ...`
and early returns all narrow the type. `map[key]` returns `V?`. `if (x is Circle)` narrows a
value to a child class or to an interface.

## 3. Errors are part of the signature

```
function parseAge(s: String): Int throws AgeError { ... throw AgeError.Negative(n) }

val age = try parseAge(s)                       // pass the error up
val age = try { parseAge(s) } catch (e) { 0 }   // handle it here
```

A `try` can have several `catch (e: Type)` blocks, tried in order, and a `finally` that runs on
every way out, including `return`, `break` and `continue`. `try (val f = open()) { ... }` calls
`f.close()` at the end. A function names one error type; to throw several kinds, give them a common
parent class or interface.

In a function that says `throws`, and in a `test`, a call that can fail needs no `try`: the error is
passed up, as in Java. Anywhere else, calling one outside `try` is a compile error. There are no unchecked
exceptions. Bugs (index out of range, overflow, `!!` on null) stop the program and report the
Xoco source line.

## 4. Types

`Int` (64-bit, overflow-checked), `Float` (64-bit), `Bool`, `Char`, `String`, `Unit`,
`List<T>`, `Map<K, V>` (insertion-ordered), `Set<T>`, tuples `(A, B)`, functions `(A) -> B`,
nullable `T?`, classes, enums with data, interfaces.

- `[...]` makes a `List`, or a `Set` where a `Set` is expected.
- Interfaces can be generic, and can be used as types (`List<Shape>`) or as bounds.
- Generics: `function <T: Comparable> biggest(xs: List<T>): T?`. Bounds are interfaces,
  `Comparable` or `Hashable`.
- Classes that define `plus`, `minus`, `times`, `div` or `rem` get the matching operator.
- Local types are inferred, including from later use (`var xs = []` then `xs.add(1)`).
- An `Int` can go where a `Float` is expected, as in Java. Nothing else is converted by itself; `x as int`
  and `toInt()` cut off what is behind the point.
- `equals`, `hashCode`, `compareTo`, `iterator` (or `hasNext` and `next`), `get`, `set`, `unaryMinus` and `not`
  are found by their names too. A class with its own `equals` needs its own `hashCode` to be a key.
- `x as T` stops the program if `x` is something else, and `x as? T` gives `null`.
- A `List<Dog>` can be given where a `List<Animal>` is expected. It is handed over for good or copied, so
  nobody can put a `Cat` among somebody else's dogs. Java's arrays only find that out while running.

### Types in front

`int size()`, `String name = "Ann"`, `(List<int> xs)` and `catch (String e)` mean the same as
`function size(): Int`, `var name: String = "Ann"`, `(xs: List<Int>)` and `catch (e: String)`. A value
made this way can change unless it is `final`, as in Java. What stands in the parentheses of a class
is the exception: it stays the same, as in a Java `record`, unless `var` is in front (`var int age`). `void`, `boolean`, `int`, `long`, `double`,
`float` and `char` are other names for `Unit`, `Bool`, `Int`, `Int`, `Float`, `Float` and `Char`, so
an `int` has 64 bits here. `public` is allowed and changes nothing. Extension functions and properties
with `get()` are only written the other way.

### Written as in Java

These are other spellings, so the checks are the same for both.

- `new T(...)` is `T(...)`, `new T(...) { ... }` is `object : T { ... }`, and `T[]` is `List<T>`. `new int[n]` is
  full of zeros. `new String[n]` is an error, because a `String` is never `null`; `new String?[n]` works.
- A constructor `Dog(String name) { ... }` becomes the list after the class name. A parameter that goes
  straight into a field is that field, and the first other fields get their values as if they were written
  behind their names. The rest runs as an `init` block. Of several constructors the one with the most
  parameters is the main one. The others start with `this(...)`, or only give fields their values.
- `switch` is `when`. It has to cover every value when it gives one, and also for enums and sealed types.
  With `case x:` a case goes on into the next one until there is a `break`. `yield` gives the value of a block.
- `return` in `x -> { ... }` ends the lambda. In `{ x -> ... }` the last line is the result.
- `Integer`, `ArrayList`, `HashMap`, `StringBuilder`, `Math`, `Arrays`, `Function` and so on stand for what
  Xoco has instead. They are not reserved: a class of your own with that name is used first.
- `Exception`, `RuntimeException`, `IllegalArgumentException`, `IllegalStateException` and
  `UnsupportedOperationException` are ordinary classes, there for every file that names one. All of them
  have to be caught or declared.
- `import java.util.List;` and `package a.b;` are read and do nothing.
- `Iterator`, `Iterable`, `Scanner`, `BufferedReader`, `Files`, `Thread`, `ExecutorService`, `AtomicInteger`,
  `ConcurrentHashMap`, `ReentrantLock`, `BlockingQueue` and `Random` are written in Xoco, and come along with
  their names. `synchronized` is a lock that belongs to the object or class.
- A parameter that is a number or text can get a new value inside the function: that is its own copy.

### Classes

- A class extends at most one class and any number of interfaces: `class Dog(name: String) :
  Animal(name), Swimmer`. A parent can be generic, also with its type filled in:
  `class Names : Repo<String>()`.
- Functions can be overridden unless they are `final` or `private`, and `override` is required.
  Calls always reach the version of the object's real class, also from inside the parent.
- `abstract` classes cannot be created, and a child has to fill in every `abstract` function.
- `sealed` classes and interfaces have all their children in the same file, which makes `when`
  over them exhaustive.
- Constructors: the main one is the list after the name; `init` blocks and starting values run in
  the order they are written. `init throws E` makes creating the object something that can fail.
- A field without a value has to get one in `init`, on every way. `late var` is checked while running
  instead. A local name without a value follows the same rule, and a `val` gets its value once.
- Other constructors are `constructor(...) : this(...)`, with a body if you like. Either can be `private`.
- Functions, methods and constructors can be overloaded. The version that fits the argument types
  most exactly is chosen, and a tie is an error.
- `static` values are shared by all. One that changes is a `Shared` inside: reading takes a copy, and a
  change happens behind the lock, so two tasks cannot trip over it. `made++` is one step.
  `object` is a class with one value, which cannot change.
- Nested classes, enums and interfaces are named `Outer.Inner`. They do not see an outer object.
- An `inner class` does: `house.Room(12)` keeps a **copy** of `house`, reachable by its names or as
  `House.this`. Java keeps a second name for the same object instead, which is what makes data races
  possible. So an inner object may not change the outer one; put what both change in a `Shared`.
- An interface with one function can be given as a lambda. `object : Shape { ... }` makes an object
  without naming its class. It has functions and `val`s; for more than that, name the class.
- Interfaces can have `static` functions and values, and functions with type parameters of their own.
- `class Loud(val inner: Square) : Shape by inner` hands over every function that `Loud` does not
  write itself. `val x: T by lazy { ... }` is worked out at the first use.

A class and all its children are stored in one shape with a tag for the real class. So a
`List<Animal>` holds the animals themselves, and a changed `Animal` is never cut down to its
parent's fields.

### Errors

`throws A, B` makes a hidden enum of the two, so a call costs no more than one `throws A`. `catch`
picks by type, and a `try` has to deal with every kind or pass it on.

### Decorators

`@timed function f()` means `val f = timed(f)`, as in Python. The name behind `@` is a function that takes
a function and gives one of the same shape. `@Override` and `@Deprecated("...")` are built in.

## 5. Lambdas

Lambdas given to built-in operations (`map`, `filter`, `forEach`, ...) are inlined: they cost
nothing, can change outer variables, and can use `try` and `return`. Lambdas given to your own
functions can read outer variables but not change them. A lambda that is stored or returned
copies or takes ownership of what it uses.

## 6. Threads and shared ownership

- `spawn { ... }` starts a task and returns `Task<T>`; `.wait()` gives its result. The task owns
  what it captures. A program waits for its tasks before it ends.
- `Shared<T>` is a value with several owners, behind a lock. `.with { ... }` works on it in place,
  `.get()` copies it out, `.set(x)` replaces it. It is freed when the last owner is gone.
- `Channel<T>` has `send`, `receive` (gives `null` once closed and empty) and `close`. `Channel<T>(5)`
  makes the sender wait when five values lie ready. `for` goes over what arrives.
- `async function` starts a task when it is called, and `await t` is `t.wait()`. Tasks are threads: this is
  about easy reading, not about ten thousand of them.
- A function with `yield` gives a `Channel`. Its body runs in a task that is one value ahead at most,
  and that ends when nobody asks any more.

Data races cannot be written: the only values two tasks can both reach are `Shared` and `Channel`.
Deadlocks and reference cycles between `Shared` values are still possible, as they are in Rust.

## 7. Files and libraries

`import a.b` loads `a/b.xoco`, next to the importing file or next to the main program, or a library
from the folder `libraries`. `collections`, `time` and `ui` come with Xoco, unless a file of yours has that name. Libraries can be made of Rust, C, C++ or Xoco: see [LIBRARIES.md](LIBRARIES.md). Names are
looked up per file. `private` hides a name from other files, and `b.name` says which one is meant.

### Windows, drawings and 3D

`ui` needs nothing but a browser that is there already: Edge, Chrome or the usual one of the system. The
program itself serves one page, only to this computer and only with a random key in the address, shown as a
window without the buttons of a browser. 2D uses the browser's canvas and 3D its WebGL 2, so the graphics card
does the work. The two talk over one line; a picture is sent only when the last one was drawn.

`Window`, `Canvas`, `World` and `Shape` are handles, like `Shared`: they can be copied, given to tasks, and
used without `mutate`. With `XOCO_WINDOW=off`, and in tests, no window opens and `press` plays the person;
with `XOCO_WINDOW=address` the program only prints where the page is.

## 8. Compiler pipeline

```
.xoco -> lexer -> parser -> check -> own -> codegen -> rustc -> native .exe
                          types    moves   Rust text
                          nulls    borrows
                          when     mutability
```

Generating Rust buys native speed and a second, independent proof: every program is also
verified by Rust's borrow checker. All user-facing errors come from Xoco itself. If Rust
ever rejects generated code, that is reported as a Xoco compiler bug.

The cost is that building Xoco programs needs a Rust toolchain. A direct native backend can
replace `codegen.rs` later without changing the language.

Built programs are cached in the user's cache folder for two weeks, so running an unchanged
program again starts at once.

### How fast it is

Xoco is compiled ahead of time to a native program, not while it runs. Everything is checked before the
program starts; only what nobody can know before, such as an index or an overflow, is checked while it
runs, and stops the program with the line where it happened.

Time compared with the same program in C (MSVC `/O2`, one Windows PC, best of three; less is faster):

| Program | Xoco / C |
|---|---|
| Fibonacci by calling itself | 1.0 |
| Prime sieve | 1.0 |
| Planets (numbers with a point) | 0.7 |
| Sorting (C uses `qsort`) | 0.3 |
| Building and dropping trees | 1.2 |
| Multiplying matrices | 1.6 |

These are six small programs and not a law. Loops over lists hold the list still, so that most checks
of an index are made once and not in every round.

## 9. Not included

Left out because they clash with one of the goals:

- Garbage collection, and with it several names for one changeable object. Use `Shared`.
- Values whose type changes while the program runs (Python), against Rust's and Java's checking.
- More than one parent class (Python): Java allows one, and many interfaces.
- Reflection, and changing classes while the program runs.
- Lifetimes, `unsafe` and macros (Rust), against "so easy a kid could do it".
- `null` in a type that does not say `?` (Java).
- Borrowed values stored in variables or fields, on purpose: that is what would need lifetimes.

Java things that are not there: `Object`, `wait` / `notify`, `CompletableFuture`, `BigInteger`, `BigDecimal`,
and regular expressions (`xoco add regex`). Printing a list shows its texts with quotes.

What 1.0.0 is honest about:

- Windows are drawn by a browser. A game with thousands of moving things is fine, a big commercial 3D game is not
  what this is for.
- Building a program needs the Rust compiler, and a first run takes about half a second or more.
- The compiler is tested on Windows, Linux and macOS, but the IDE has mostly been used on Windows.
- Libraries whose functions depend on Rust's type parameters or macros (`serde`, `tokio`) need a few
  lines of Rust by hand.
