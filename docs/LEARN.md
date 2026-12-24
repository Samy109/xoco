# Learn Xoco

This guide starts from zero. Every example is a whole program: put it in a file such as
`hello.xoco` and run it with `xoco hello.xoco`.

## 1. Say hello

```xoco
println("Hello!")
```
```text
Hello!
```

A program runs from top to bottom. `//` starts a note that the computer skips.

## 2. Remember things

```xoco
val name = "Ada"      // never changes
var score = 10        // can change
score += 5
score++
println("$name has $score points")
println("Half of that is ${score / 2}")
```
```text
Ada has 16 points
Half of that is 8
```

Use `val` unless the value has to change. `$name` puts a value inside text; use `${...}` for
anything longer than a name.

The basic kinds of value are `Int` (whole numbers), `Float` (numbers with a point), `String`
(text), `Bool` (`true` or `false`) and `Char` (one letter, as in `'a'`). You rarely write them,
because Xoco works them out.

## 3. Make decisions

```xoco
val age = 12
if (age < 13) {
    println("child")
} else if (age < 20) {
    println("teenager")
} else {
    println("adult")
}

val ticket = when (age) {
    0..3 -> 0
    4..17 -> 5
    else -> 10
}
println("That is $ticket euros")
```
```text
child
That is 5 euros
```

`&&` means "and", `||` means "or", `!` means "not". `when` must cover every possibility: if you
forget one, Xoco tells you which.

## 4. Repeat

```xoco
for (i in 1..3) print("$i ")
for (i in 3 downTo 1) print("$i ")
for (i in 0..<10 step 5) print("$i ")
repeat(2) { print("hey ") }
println()

var n = 1
while (n < 100) n *= 2
println(n)
```
```text
1 2 3 3 2 1 0 5 hey hey 
128
```

`break` leaves a loop and `continue` goes on to the next round. To leave an outer loop, give it a
name. The loop you know from Java works too, and so does `test ? a : b`:

```xoco
rows: for (var y = 1; y <= 3; y++) {
    for (x in 1..3) {
        if (x * y == 4) break rows
        print(x * y > 2 ? "big " : "small ")
    }
}
println()
```
```text
small small big small 
```

## 5. Write functions

```xoco
fun add(a: Int, b: Int): Int {
    return a + b
}

fun greet(name: String, word: String = "Hello") = "$word, $name!"

fun main() {
    println(add(2, 3))
    println(greet("Bob"))
    println(greet("Bob", word = "Bye"))
}
```
```text
5
Hello, Bob!
Bye, Bob!
```

Once a file has a `main` function, the program starts there.

Functions can share a name if they take different things. `...` accepts any number of values,
and they arrive as a list:

```xoco
fun area(side: Int): Int = side * side
fun area(width: Int, height: Int): Int = width * height
fun total(numbers: Int...): Int = numbers.sum()

fun main() {
    println(area(3), area(3, 4))
    println(total(), total(1, 2, 3))
}
```
```text
9 12
0 6
```

### If you know Java

You can also put the type in front of the name, as in Java. Both ways mean the same, and you can mix
them:

```xoco
class Counter(String name) {
    int count = 0;

    mut void add(int amount) {
        this.count += amount;
    }

    boolean empty() {
        return this.count == 0;
    }
}

void main() {
    Counter c = Counter("apples");
    println(c.empty());
    c.add(3);
    println(c.name + ": " + c.count);
}
```
```text
true
apples: 3
```

`void` means "gives nothing back". `int` and `long` are other names for `Int`, `double` and `float`
for `Float`, `boolean` for `Bool`, and `char` for `Char`. A variable made this way can change, unless
you write `final` in front.

`mut` is the one new word: it marks a function that changes its object. Chapter 8 says more about it.

## 6. Lists, maps and sets

```xoco
var animals = ["cat", "dog"]
animals.add("owl")
println(animals[0])          // counting starts at 0
println(animals[-1])         // from the end
println(animals.size)
for (a in animals) print("$a ")
println()

var ages = ["Ann": 30, "Bo": 25]
ages["Cy"] = 41
for ((name, age) in ages) print("$name=$age ")
println()

val seen: Set<Int> = [1, 2, 2, 3]
println(seen.size)
println(2 in seen)
```
```text
cat
owl
3
cat dog owl 
Ann=30 Bo=25 Cy=41 
3
true
```

You can build and transform collections in one line:

```xoco
val numbers = [4, 8, 15, 16, 23, 42]
println([n * n for n in numbers if n < 10])
println(numbers.filter { it % 2 == 0 }.map { it / 2 })
println(numbers.sumOf { it })
println(["pear", "fig"].sortedBy { it.size })
println([(x, y) for x in 1..2 for y in 1..2])
```
```text
[16, 64]
[2, 4, 8, 21]
108
["fig", "pear"]
[(1, 1), (1, 2), (2, 1), (2, 2)]
```

Take a part with `[from..to]`, build a map in one line, and unpack pairs into names:

```xoco
val letters = ["a", "b", "c", "d"]
println(letters[1..2], letters[-1], "chocolate"[0..3])
println([word: word.size for word in ["fig", "pear"]])
val (small, large) = (1, 100)
println(small + large)
```
```text
["b", "c"] d choc
["fig": 3, "pear": 4]
101
```

`{ ... }` after a function name is a *lambda*: a small piece of code you hand over. `it` is the
value it gets. To name it, write `{ n -> n * 2 }`.

## 7. Something might be missing

A type with `?` might be `null`, which means "nothing here". Xoco never lets you use it by accident.

```xoco
val ages = ["Ann": 30]
val age = ages["Zed"]          // Int?
println(age ?: 0)              // a fallback
if (age != null) println(age + 1) else println("nobody")

val typed = "12a".toInt()      // Int?, because it might not be a number
println(typed)

val word = ["hi", "yo"].first()  // String?, because a list can be empty
println(word?.uppercase())     // only if it is there
```
```text
0
nobody
null
HI
```

`value!!` means "I am sure it is there". If you are wrong, the program stops and shows the line.

## 8. Make your own types

```xoco
class Dog(name: String) {
    var energy = 10

    fun describe(): String = "$name has $energy energy"

    mut fun play(minutes: Int) {
        energy -= minutes
    }
}

fun main() {
    var rex = Dog("Rex")
    rex.play(3)
    println(rex.describe())
}
```
```text
Rex has 7 energy
```

- What goes in the parentheses is what you need to make one. There is no `new`.
- A function that changes its object says so: `mut fun`.
- `private` hides a field or function from the outside.

A `data class` is for plain facts:

```xoco
data class Point(x: Int, y: Int) {
    fun plus(other: Point): Point = Point(x + other.x, y + other.y)
}

fun main() {
    val p = Point(1, 2)
    println(p + Point(10, 10))
    println(p.copy(y = 9))
    println(p == Point(1, 2))
}
```
```text
Point(x=11, y=12)
Point(x=1, y=9)
true
```

An `enum` is one of several cases, and each case can hold values:

```xoco
enum Shape {
    Circle(radius: Float)
    Square(side: Float)
    Nothing
}

fun area(s: Shape): Float = when (s) {
    Circle(r) -> 3.14 * r * r
    Square(side) -> side * side
    Nothing -> 0.0
}

fun main() {
    for (s in [Shape.Circle(1.0), Shape.Square(3.0), Shape.Nothing]) println(area(s))
}
```
```text
3.14
9.0
0.0
```

An `interface` is a promise about what something can do:

```xoco
interface Speaker {
    fun sound(): String
    fun speak(): String = "It says ${sound()}"
}

class Cat : Speaker { fun sound(): String = "meow" }
class Robot(id: Int) : Speaker { fun sound(): String = "beep $id" }

fun main() {
    val all: List<Speaker> = [Cat(), Robot(7)]
    for (s in all) {
        println(s.speak())
        if (s is Robot) println("robot number ${s.id}")
    }
}
```
```text
It says meow
It says beep 7
robot number 7
```

If an interface asks for one function only, a lambda will do:

```xoco
interface Rule { fun allows(age: Int): Bool }

fun check(rule: Rule, age: Int) { println(rule.allows(age) ? "come in" : "sorry") }

fun main() {
    check({ it >= 12 }, 10)
    check({ it < 100 }, 10)
}
```
```text
sorry
come in
```

You can also add functions to types that already exist:

```xoco
fun String.shout(): String = this.uppercase() + "!"

fun main() { println("hey".shout()) }
```
```text
HEY!
```

### Classes that build on other classes

A class can extend one other class, as in Java. It gets everything the parent has, and can
`override` what it does differently:

```xoco
abstract class Animal(name: String) {
    abstract fun sound(): String
    fun speak(): String = "$name says ${sound()}"
}

class Cow(name: String) : Animal(name) {
    override fun sound(): String = "moo"
}

class Dog(name: String, tricks: Int) : Animal(name) {
    override fun sound(): String = "woof"
    override fun speak(): String = super.speak() + " and knows $tricks tricks"
}

fun main() {
    val all: List<Animal> = [Cow("Bella"), Dog("Rex", 3)]
    for (a in all) println(a.speak())
}
```
```text
Bella says moo
Rex says woof and knows 3 tricks
```

- `abstract` means "each child fills this in". You cannot make an object of an abstract class.
- `super` is the parent's version, `protected` is for the class and its children, and `final`
  forbids changing or extending.
- A class has one parent, and as many interfaces as you like: `class Duck : Bird(), Swimmer`.

A `sealed` class or interface has all its children in the same file. So `when` knows them all, and
tells you if you forget one:

```xoco
sealed class Ticket(price: Int)
class Child(price: Int, age: Int) : Ticket(price)
class Adult(price: Int) : Ticket(price)

fun describe(t: Ticket): String = when (t) {
    is Child -> "child of ${t.age}, ${t.price} euros"
    is Adult -> "adult, ${t.price} euros"
}

fun main() {
    println(describe(Child(5, 9)))
    println(describe(Adult(10)))
}
```
```text
child of 9, 5 euros
adult, 10 euros
```

### More for classes

```xoco
class Account private(owner: String, var cents: Int) {
    static val bank = "Xoco Bank"
    static fun open(owner: String): Account = Account(owner, 0)

    init { assert(owner.isNotEmpty(), "an account needs an owner") }

    val euros: Float get() = cents.toFloat() / 100.0

    var nickname: String = "none" set(value) { field = value.trim() }

    mut fun deposit(amount: Int) { cents += amount }
}

object Settings { val language = "en" }

fun main() {
    var a = Account.open("Ann")
    a.deposit(250)
    a.nickname = "  piggy  "
    println(Account.bank, a.euros, a.nickname, Settings.language)
}
```
```text
Xoco Bank 2.5 piggy en
```

- `static` belongs to the class and not to one object. `init` runs when an object is made.
- `get()` works a value out each time. `set(value)` runs when somebody gives a new one; `field` is
  the stored value.
- `private` before the parentheses means that only the class itself can make one.
- `object` is a class with exactly one value.
- A second way to make an object is `constructor(side: Int) : this(side, side)`.
- A class, enum or interface can be written inside another class: `Game.Player("Ann")`.

### Handy extras

```xoco
interface Shape {
    fun area(): Float
    static fun square(side: Float): Shape = object : Shape {    // no name needed
        override fun area(): Float = side * side
    }
}

class House(val name: String) {
    val sign: String by lazy { "* $name *" }        // worked out when first asked for

    inner class Room(val size: Int) {               // knows its house
        fun about(): String = "$size m2 in $name"
    }
}

class Loud(val inner: Shape) : Shape by inner {      // does what `inner` does, and more
    fun shout() { println("${area()}!") }
}

fun twice(own f: (Int) -> Int): (Int) -> Int = { x -> f(f(x)) }

@twice                                              // hands the function to `twice`
fun addTen(n: Int): Int = n + 10

fun main() {
    val villa = House("Villa")
    println(villa.sign)
    println(villa.Room(12).about())
    Loud(Shape.square(2.0)).shout()
    println(addTen(1))
}
```
```text
* Villa *
12 m2 in Villa
4.0!
21
```

An inner object has its own copy of the outer one. If both should change the same thing, put it in a
`Shared` (chapter 11).

## 9. Who owns it?

This is the one idea that other easy languages do not have. It is why Xoco needs no garbage
collector, and why whole families of bugs cannot happen.

**Every list, map and object has one owner.** Think of a toy: you can let somebody look at it,
let them change it, or give it away.

```xoco
fun look(toys: List<String>) { println("I see ${toys.size}") }
fun paint(mut toys: List<String>) { toys.add("red paint") }
fun keep(own toys: List<String>) { println("mine now: $toys") }

fun main() {
    var toys = ["car"]
    look(toys)           // they look, you keep it
    paint(mut toys)      // they change it, you keep it
    keep(own toys)       // it is theirs now
}
```
```text
I see 1
mine now: ["car", "red paint"]
```

After `keep(own toys)`, using `toys` is a mistake, and Xoco finds it before the program runs:

```xoco-error use-after-move
fun main() {
    val toys = ["car"]
    val hers = toys      // given away
    println(toys)        // it is gone!
    println(hers)
}
```

If you both need one, make a copy: `val hers = toys.clone()`.

Numbers, text and data classes made only of `val`s are simply copied, so you never have to
think about them.

Two more things worth knowing:

- You cannot change a list while you are looping over it. To change its items, write
  `for (mut x in list)`.
- To take a value out of a field that may be `null`, write `field.take()`. It leaves `null` behind.

## 10. When things go wrong

A function that can fail says so with `throws`. Whoever calls it has to decide what to do.

```xoco
fun half(n: Int): Int throws String {
    if (n % 2 != 0) throw "$n is odd"
    return n / 2
}

fun quarter(n: Int): Int throws String = try half(try half(n))   // pass the problem on

fun main() {
    println(try { quarter(12) } catch (e) { 0 })
    try {
        println(quarter(6))
    } catch (e) {
        println("Oh no: $e")
    }
}
```
```text
3
Oh no: 3 is odd
```

The thrown value can be any type; an `enum` of problems works well. You can catch each kind by
itself, and `finally` runs whatever happens. An object made in `try (...)` is closed for you:

```xoco
class Missing(name: String)
class Broken(line: Int)

class Book(name: String) {
    fun close() { println("closing $name") }
}

fun read(n: Int): Int throws Missing {
    if (n == 0) throw Missing("page")
    return n
}
fun check(n: Int): Int throws Broken {
    if (n > 5) throw Broken(n)
    return n
}

fun main() {
    for (n in [1, 0, 9]) {
        try (val book = Book("book $n")) {
            println(check(read(n)))
        } catch (e: Missing) {
            println("missing ${e.name}")
        } catch (e: Broken) {
            println("broken at ${e.line}")
        } finally {
            println("next")
        }
    }
}
```
```text
1
closing book 1
next
closing book 0
missing page
next
closing book 9
broken at 9
next
```

A function that can fail in two ways names both: `fun load(): Int throws Missing, Broken`. Whoever
calls it catches them one by one, as above, or with one `catch (e)`.

## 11. Do several things at once

```xoco
fun slow(n: Int): Int {
    sleep(20)
    return n * 10
}

fun main() {
    val tasks = [spawn { slow(n) } for n in 1..3]
    println(tasks.map { it.wait() })

    val counter = Shared(0)
    val workers = [spawn { repeat(100) { counter.with { it += 1 } } } for _ in 1..4]
    workers.forEach { it.wait() }
    println(counter.get())
}
```
```text
[10, 20, 30]
400
```

`Shared` is for a value with several owners. Only one task can be inside `with { ... }` at a
time, so tasks cannot trip over each other. A `Channel<T>` passes values from task to task with
`send`, `receive` and `close`.

If you like, `async` writes the `spawn` for you, and `await` the `wait()`:

```xoco
async fun slow(n: Int): Int {
    sleep(20)
    return n * 10
}

fun main() {
    val a = slow(1)         // both are at work now
    val b = slow(2)
    println(await a + await b)
}
```
```text
30
```

### Values one by one

A function with `yield` hands out one value and goes on when somebody wants the next. So it can even
have no end:

```xoco
fun doubles(): Channel<Int> {
    var n = 1
    while (true) {
        yield n
        n *= 2
    }
}

fun main() {
    for (n in doubles()) {
        if (n > 20) break
        println(n)
    }
}
```
```text
1
2
4
8
16
```

## 12. Several files

`import shapes` makes everything in `shapes.xoco` available, except what is `private`.
`import tools.text` looks for `tools/text.xoco`. If two files use the same name, say which one you
mean: `shapes.area(...)`.

### Libraries

Other people have solved many problems already. `xoco add regex` gets a library that finds patterns
in text. It is made in Rust, but you use it with plain Xoco:

```
import regex

fun main() {
    val numbers = try { Regex("[0-9]+") } catch (e) { panic(e) }
    for (m in numbers.findIter("3 cats and 12 dogs")) println(m.asStr)
}
```

`xoco libraries` shows what you have, and `xoco remove regex` takes it out. Libraries can also be made
in C and C++, or by you: see [LIBRARIES.md](LIBRARIES.md).

## 13. Test your code

A `test` block says what has to be true. It stands in any file, next to the code or in a file of
its own:

```xoco
fun half(n: Int): Int = n / 2

test "half of ten" {
    assert(half(10) == 5)
}

test "half of nothing" {
    assert(half(0) == 0, "nothing stays nothing")
}

fun main() {
    println("The tests do not run here. ${half(8)}")
}
```
```text
The tests do not run here. 4
```

`xoco test` runs the tests of all files in a folder, and `xoco test shapes.xoco` those of one file.
In the IDE there is a green arrow next to every test.

`xoco format` tidies the spaces and lines of your files, so that all code looks the same.

## 14. Useful things to know

| Want | Write |
|---|---|
| Ask a question | `ask("Name? ")` |
| Text to number | `"42".toInt()` (gives `Int?`) |
| Number to text | `n.toString()`, or `"$n"` |
| Random number | `random(1..6)` |
| Round to 2 decimals | `x.format(2)` |
| Split and join | `text.split(",")`, `list.joinToString(", ")` |
| Part of a list or text | `items[1..3]` |
| Read and write files | `try readFile("a.txt")`, `try writeFile("a.txt", text)` |
| Biggest, smallest, average | `list.max()`, `list.min()`, `list.average()` |
| Loop with a counter | `for ((i, x) in list.withIndex())` |
| Two lists side by side | `names.zip(ages)` |
| Command line arguments | `args()` |
| Stop with a message | `panic("why")` |

Bigger programs are in the [examples](../examples/) folder. The exact rules are in
[DESIGN.md](DESIGN.md).
