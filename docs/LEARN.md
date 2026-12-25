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

A name can get its value later. Xoco makes sure that it has one on every way before you use it:

```xoco
val age = 12
val group: String
if (age < 13) {
    group = "child"
} else {
    group = "teenager"
}
println(group)
```
```text
child
```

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

A case can hold several values or a range, and `when` without a value in front takes the first line that
is true. `if` gives a value too:

```xoco
function kind(n: Int): String = when (n) {
    0 -> "nothing"
    1, 2, 3 -> "a few"
    in 4..99 -> "many"
    else -> "a lot"
}

function main() {
    for (n in [0, 2, 50, 1000]) print("${kind(n)}, ")
    println()

    val rain = true
    val cold = false
    val wear = when {
        rain && cold -> "a thick coat"
        rain -> "a raincoat"
        else -> "a shirt"
    }
    println(wear)

    val size = if (wear.size > 10) "long" else "short"
    println(size)
}
```
```text
nothing, a few, many, a lot, 
a raincoat
short
```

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

`do` looks at the condition afterwards, so it runs at least once:

```xoco
var n = 1
do {
    print("$n ")
    n *= 3
} while (n < 30)
println()
```
```text
1 3 9 27 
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
function add(a: Int, b: Int): Int {
    return a + b
}

function greet(name: String, word: String = "Hello") = "$word, $name!"

function main() {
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
function area(side: Int): Int = side * side
function area(width: Int, height: Int): Int = width * height
function total(numbers: Int...): Int = numbers.sum()

function main() {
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

    mutate void add(int amount) {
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
you write `final` in front. Only what stands in the parentheses of a class stays the same, unless you
write `var int age`.

`mutate` is the one new word: it marks a function that changes its object. Chapter 8 says more about it.

In older programs you may see `fun` for `function` and `mut` for `mutate`. These short words still work, and
`xoco format` turns them into the long ones.

A whole class can be written the way Java does it, with a constructor, `new`, `extends`, `implements`
and `switch`:

```xoco
interface Sleeper {
    void sleep();
}

abstract class Animal {
    protected String name;

    Animal(String name) {
        this.name = name;
    }

    String getName() { return name; }

    abstract String sound();
}

class Dog extends Animal implements Sleeper {
    private int age;

    public Dog(String name, int age) {
        super(name);
        this.age = age;
    }
    public Dog(String name) { this(name, 1); }

    @Override
    public String sound() { return "Woof"; }

    public void sleep() { println("$name sleeps"); }

    public String stage() {
        return switch (age) {
            case 0, 1 -> "puppy";
            default -> "dog";
        };
    }
}

public class Main {
    public static void main(String[] args) {
        List<Dog> dogs = new ArrayList<>();
        dogs.add(new Dog("Rex", 4));
        dogs.add(new Dog("Bo"));
        for (Dog d : dogs) {
            System.out.println(d.getName() + " the " + d.stage() + " says " + d.sound());
        }
        dogs[0].sleep();
        int[] numbers = {3, 1, 2};
        Arrays.sort(numbers);
        println(Arrays.toString(numbers) + " " + Math.max(2, 5));
    }
}
```
```text
Rex the dog says Woof
Bo the puppy says Woof
Rex sleeps
[1, 2, 3] 5
```

Both ways make the same program, so take the one you like. Most things also have a shorter form:

| As in Java | Shorter |
|---|---|
| `new Dog("Rex")` | `Dog("Rex")` |
| a constructor with `this.name = name;` | `class Dog(val name: String)` |
| `class A extends B implements C` | `class A : B(), C` |
| `static void main(String[] args)` in a class | `function main()`, or no `main` at all |
| `System.out.println(x)`, `System.out.printf(...)` | `println(x)`, `println("$name is $age")` |
| `new ArrayList<Integer>()`, `new HashMap<>()` | `[]`, `[:]`; the types are `List`, `Map`, `Set` |
| `int[] a = {1, 2}`, `new int[5]`, `new int[2][3]` | `val a = [1, 2]`, `List(5) { 0 }`; an array is a `List` |
| `Integer`, `Double`, `Boolean`, `Character` | `Int`, `Float`, `Bool`, `Char` |
| `for (Dog d : dogs)` | `for (d in dogs)` |
| `x instanceof Dog d`, `(Dog) x`, `(int) 2.5` | `x is Dog`, `x as Dog`, `2.5 as Int` |
| `switch (x) { case 1 -> ...; default -> ... }`, also with `case 1:` and `break` | `when (x) { 1 -> ... else -> ... }` |
| `x -> x + 1`, `(a, b) -> a + b`, `Function<Int, Int>` | `{ it + 1 }`, `{ a, b -> a + b }`, `(Int) -> Int` |
| `record Point(int x, int y) {}`, `p.x()` | `data class Point(val x: Int, val y: Int)`, `p.x` |
| `throw new IllegalArgumentException("...")`, `catch (Exception e)` | any class, or just text: `throw "too old"` |
| `text.charAt(0)`, `text.substring(1, 3)`, `text.length()` | `text[0]`, `text[1..<3]`, `text.size` |
| `map.put(k, v)`, `map.getOrDefault(k, 0)` | `map[k] = v`, `map[k] ?: 0` |
| `Math.sqrt(x)`, `Integer.parseInt(text)` | `x.sqrt()`, `text.toInt()` |
| `StringBuilder` | a `String` with `+=` |
| `String.format("%.2f", x)` | `x.format(2)` |
| `ArrayDeque`, `Stack`, `PriorityQueue`, `TreeMap`, `TreeSet` | `Queue`, `Stack`, `PriorityQueue`, `SortedMap`, `SortedSet` from `import collections`; the Java names need no `import` |
| `for (Map.Entry<String, Integer> e : ages.entrySet())` | `for ((name, age) in ages)` |
| `map.merge(k, 1, Integer::sum)` | `map[k] = (map[k] ?: 0) + 1` |
| `map.computeIfAbsent(k, x -> new ArrayList<>()).add(1)` | `map.getOrPut(k) { [] }.add(1)` |
| `list.stream().mapToInt(Dog::getAge).sum()`, `.collect(Collectors.toList())` | `list.sumOf { it.age }`; a list has `map`, `filter` and the rest itself |
| `dogs.sort(Comparator.comparing(Dog::getName))` | `dogs.sortBy { it.name }` |
| `LocalDate`, `LocalDateTime` | `Date`, `DateTime` from `import time` |
| `Optional<Dog>` | `Dog?` |
| `synchronized`, `AtomicInteger`, `ReentrantLock`, `ConcurrentHashMap` | `Shared` |
| `new Thread(() -> ...).start()`, `Executors.newFixedThreadPool(4)`, `Future` | `spawn { ... }`, `Task` |
| `BlockingQueue` | `Channel` |
| `new Scanner(System.in)`, `new BufferedReader(...)` | `readLine()`, `ask("...")` |
| `Files.readString(Path.of("a.txt"))`, `FileWriter` | `readFile("a.txt")`, `writeFile("a.txt", text)` |

These work as in Java, too: `static` values that change, `static { }` blocks, enums with fields and
functions, `Iterator` and `Iterable`, `Optional`, anonymous classes, generic classes inside each other,
`a = b = 0`, `while ((line = in.readLine()) != null)`, and functions that give back `this`. `Integer.parseInt`
gives an `Int?`, because the text might not be a number, or throws a `NumberFormatException` when you catch one.

Four things are stricter than in Java, and they are what keeps a program safe:

- A function that changes its object says `mutate`.
- A function that can fail says `throws`, also for a `RuntimeException`. Whoever calls it catches the
  problem, or says `throws` too.
- `null` only fits where the type says `?`.
- An object has one owner. To put it into a second place, give it away or take a copy: `dog.clone()`.

```xoco
class Ticket {
    static int made = 0;
    int number;
    Ticket() { number = ++made; }
}

class Countdown implements Iterable<Integer> {
    private int from;
    Countdown(int from) { this.from = from; }
    public Iterator<Integer> iterator() {
        return new Iterator<Integer>() {
            int next = from;
            public boolean hasNext() { return next > 0; }
            public Integer next() { return next--; }
        };
    }
}

void main() throws InterruptedException {
    for (int i = 0; i < 3; i++) new Ticket();
    System.out.println("tickets: " + Ticket.made);
    for (int n : new Countdown(3)) System.out.print(n + " ");
    System.out.println();

    ExecutorService pool = Executors.newFixedThreadPool(4);
    Future<Integer> sum = pool.submit(() -> 20 + 22);
    System.out.println(sum.get());
    pool.shutdown();
}
```
```text
tickets: 3
3 2 1 
42
```

What is not there, on purpose: a garbage collector, `wait` and `notify`, reflection, and regular
expressions (they are a [library](LIBRARIES.md)). There is also no `Object` or `Any`: when a list holds different things, give them
an interface or a parent class together, as in chapter 8, and write `List<Animal>`.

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

A map gives `null` for a key that is not there, so say with `?:` what to use then. An empty list or map
needs its type: `var names: List<String> = []`, `var ages = Map<String, Int>()`.

```xoco
var counts = Map<Char, Int>()
for (c in "banana") counts[c] = (counts[c] ?: 0) + 1
println(counts)
var g = Map<Int, List<String>>()
for (w in ["fig", "pear", "plum"]) g.getOrPut(w.size) { [] }.add(w)
println(g)
```
```text
['b': 1, 'a': 3, 'n': 2]
[3: ["fig"], 4: ["pear", "plum"]]
```

`getOrPut` gives the value for a key, and puts one there first if there is none. `ages.remove("Ann")` takes a
key out, and `ages.keys` and `ages.values` are lists.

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
value it gets. To name it, write `{ n -> n * 2 }`. A function that is there already can be handed over
by its name, with `::`. And `sortedWith` lets you say yourself which of two comes first:

```xoco
val words = ["pear", "fig", "banana"]
println(words.map(String::uppercase))
println(words.sortedWith { a, b -> b.size - a.size })
```
```text
["PEAR", "FIG", "BANANA"]
["banana", "pear", "fig"]
```

### Queues, stacks and things in order

`import collections` brings five more. A `Queue` gives back what came first, a `Stack` what came last,
and a `PriorityQueue` the smallest. `SortedMap` and `SortedSet` always keep their order:

```xoco
import collections

function main() {
    var line = Queue<String>()
    line.add("Ann")
    line.add("Bo")
    println(line.poll(), line.size)

    var jobs = PriorityQueue<Int>()
    for (n in [7, 2, 5]) jobs.add(n)
    while (jobs.isNotEmpty()) print("${jobs.poll() ?: 0} ")
    println()

    var prices = SortedMap<Int, String>()
    prices[10] = "small"
    prices[50] = "large"
    println(prices.floorKey(30), prices)
}
```
```text
Ann 1
2 5 7 
10 [10: small, 50: large]
```

`PriorityQueueBy({ a, b -> b - a })` takes its own order. Taking something from an empty one gives `null`.
A `Queue` also works from the other end: `addFirst`, `pollLast` and `peekLast`.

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
`name?.let { println(it) }` runs only when there is a value.
A check like `if (head != null)` also works for a field of a class, until something could have changed it.

## 8. Make your own types

```xoco
class Dog(name: String) {
    var energy = 10

    function describe(): String = "$name has $energy energy"

    mutate function play(minutes: Int) {
        energy -= minutes
    }
}

function main() {
    var rex = Dog("Rex")
    rex.play(3)
    println(rex.describe())
}
```
```text
Rex has 7 energy
```

- What goes in the parentheses is what you need to make one. `new Dog("Rex")` works too.
- It is a field already: write `$name` or `rex.name`, and do not declare it again inside.
- A function that changes its object says so: `mutate function`.
- `private` hides a field or function from the outside.

A `data class` is for plain facts:

```xoco
data class Point(x: Int, y: Int) {
    function plus(other: Point): Point = Point(x + other.x, y + other.y)
}

function main() {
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

function area(s: Shape): Float = when (s) {
    Circle(r) -> 3.14 * r * r
    Square(side) -> side * side
    Nothing -> 0.0
}

function main() {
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
    function sound(): String
    function speak(): String = "It says ${sound()}"
}

class Cat : Speaker { function sound(): String = "meow" }
class Robot(id: Int) : Speaker { function sound(): String = "beep $id" }

function main() {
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
interface Rule { function allows(age: Int): Bool }

function check(rule: Rule, age: Int) { println(rule.allows(age) ? "come in" : "sorry") }

function main() {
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
function String.shout(): String = this.uppercase() + "!"

function main() { println("hey".shout()) }
```
```text
HEY!
```

### Classes that build on other classes

A class can extend one other class, as in Java. It gets everything the parent has, and can
`override` what it does differently:

```xoco
abstract class Animal(name: String) {
    abstract function sound(): String
    function speak(): String = "$name says ${sound()}"
}

class Cow(name: String) : Animal(name) {
    override function sound(): String = "moo"
}

class Dog(name: String, tricks: Int) : Animal(name) {
    override function sound(): String = "woof"
    override function speak(): String = super.speak() + " and knows $tricks tricks"
}

function main() {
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

function describe(t: Ticket): String = when (t) {
    is Child -> "child of ${t.age}, ${t.price} euros"
    is Adult -> "adult, ${t.price} euros"
}

function main() {
    println(describe(Child(5, 9)))
    println(describe(Adult(10)))
}
```
```text
child of 9, 5 euros
adult, 10 euros
```

`is` asks which kind something is, and after that Xoco treats it as that kind. `as` says it straight
away, and stops the program if you are wrong. `as?` gives `null` instead:

```xoco
abstract class Pet(name: String)
class Parrot(name: String, words: Int) : Pet(name)
class Fish(name: String) : Pet(name)

function main() {
    val pets: List<Pet> = [Parrot("Polly", 40), Fish("Dot")]
    for (p in pets) {
        if (p is Parrot) println("${p.name} knows ${p.words} words")
    }
    println((pets[0] as Parrot).words)
    println((pets[1] as? Parrot)?.words)
    println(7 as double, 3.9 as int)
}
```
```text
Polly knows 40 words
40
null
7.0 3
```

### Interface or abstract class?

Both say what a class must be able to do. This is the difference:

| | `interface` | `abstract class` |
|---|---|---|
| Is for | things that **can do** the same | things that **are** the same kind |
| Keeps values | no, the class does that | yes, in its parentheses and fields |
| How many for one class | as many as you like | one |
| You write | `class Song : Playable` | `class Gold(...) : Account(...)` |

An `interface` lists functions without a body. A class that names the interface after the `:` has to
have all of them. A function with a body comes for free. With the types in front, as in Java:

```xoco
interface Playable {
    int minutes();
    String title();
    String info() { return title() + ", " + minutes() + " min"; }
}

class Song(String name, int length) : Playable {
    override int minutes() { return length; }
    override String title() { return name; }
}

class Podcast(String topic) : Playable {
    override int minutes() { return 45; }
    override String title() { return "All about " + topic; }
}

void main() {
    List<Playable> list = [Song("Morning", 3), Podcast("bees")];
    for (p in list) {
        println(p.info());
    }
}
```
```text
Morning, 3 min
All about bees, 45 min
```

An `abstract class` keeps what all its children share, and leaves open what each does in its own way.
The child gives the parent its values after the `:`, as in `Account(owner, balance)`:

```xoco
abstract class Account(final String owner, var int balance) {
    abstract int fee();

    mutate void withdraw(int amount) {
        balance -= amount + fee();
    }
}

class Basic(String owner, int balance) : Account(owner, balance) {
    override int fee() { return 1; }
}

class Gold(String owner, int balance) : Account(owner, balance) {
    override int fee() { return 0; }
}

void main() {
    Basic a = Basic("Ann", 100);
    Gold b = Gold("Bo", 100);
    a.withdraw(20);
    b.withdraw(20);
    println(a.owner + ": " + a.balance);
    println(b.owner + ": " + b.balance);
}
```
```text
Ann: 79
Bo: 80
```

A class can have both: first the parent, then the interfaces. This is the same idea with the types
behind the names:

```xoco
interface Switchable { mutate function toggle() }
interface Named { function title(): String }

abstract class Device(var on: Bool) {
    function state(): String = if (on) "on" else "off"
}

class Lamp(place: String) : Device(false), Switchable, Named {
    override mutate function toggle() { on = !on }
    override function title(): String = "lamp on the $place"
}

function show(thing: Named) { println(thing.title()) }

function main() {
    var lamp = Lamp("desk")
    lamp.toggle()
    show(lamp)
    println(lamp.state())
}
```
```text
lamp on the desk
on
```

- A parent class has parentheses after its name, `Device(false)`. An interface has none, `Named`.
- If a function changes the object, the interface says `mutate` too.
- If a class forgets a function, Xoco says `missing-method` and names it.
- You cannot make an object of an interface or an abstract class, only of a class that builds on it.
- Not sure? Take an interface. Take an abstract class when the children share values.

### More for classes

```xoco
class Account private(owner: String, var cents: Int) {
    static val bank = "Xoco Bank"
    static function open(owner: String): Account = Account(owner, 0)

    init { assert(owner.isNotEmpty(), "an account needs an owner") }

    val euros: Float get() = cents.toFloat() / 100.0

    var nickname: String = "none" set(value) { field = value.trim() }

    mutate function deposit(amount: Int) { cents += amount }
}

object Settings { val language = "en" }

function main() {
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
- A field can get its first value in `init`: write `val area: Float`, or `final double area`, without
  one. If it only comes later, write `late var`; using it too early stops the program.
- `get()` works a value out each time. `set(value)` runs when somebody gives a new one; `field` is
  the stored value.
- `private` before the parentheses means that only the class itself can make one.
- `object` is a class with exactly one value.
- A second way to make an object is `constructor(side: Int) : this(side, side)`.
- A class, enum or interface can be written inside another class: `Game.Player("Ann")`.

A class can say itself what `==`, `<`, sorting and loops mean for it. It only needs functions with the
right names. Whoever writes `equals` also writes `hashCode`, or the objects cannot be keys of a map:

```xoco
class Card(String name, int value) : Comparable {
    override function equals(other: Card): Bool = value == other.value
    override function hashCode(): Int = value          // or 31 * name.hashCode() + value
    override function compareTo(other: Card): Int = value - other.value
    override function toString(): String = "[$name]"
}

class Hand(cards: List<Card>) {
    function iterator(): List<Card> = cards.sorted()
}

function main() {
    val hand = Hand([Card("king", 13), Card("two", 2)])
    for (c in hand) print("$c ")
    println(Card("king", 13) == Card("roi", 13))
}
```
```text
[two] [king] true
```

`iterator` gives a list, or anything else that `for` can go through. An object with `hasNext()` and
`mutate function next()` works too, as in Java. `plus`, `minus`, `times`, `div`, `rem`, `unaryMinus` and `not` are for
the signs, `get` and `set` for `[ ]`.

### For every type

A class or function can work with any type. The name in `<...>` stands for the type, and Xoco works out
which one it is. `T: Comparable` asks for a type that has an order:

```xoco
class Box<T>(var item: T) {
    function look(): T = item.clone()
    mutate function swap(own other: T) { item = other }
}

function <T> twice(item: T): List<T> = [item.clone(), item.clone()]

function <T: Comparable> largest(items: List<T>): T? {
    var best = items.first()
    for (x in items) {
        if (best == null || x > best) best = x.clone()
    }
    return best
}

function main() {
    var box = Box("apple")
    box.swap("pear")
    println(box.look())
    println(twice(7), twice("ha"))
    println(largest([3, 9, 4]), largest(["fig", "pear"]))
}
```
```text
pear
[7, 7] ["ha", "ha"]
9 pear
```

`clone()` is needed because `look` only lends the item out: the box still owns it (chapter 9).

### Handy extras

```xoco
interface Shape {
    function area(): Float
    static function square(side: Float): Shape = object : Shape {    // no name needed
        override function area(): Float = side * side
    }
}

class House(val name: String) {
    val sign: String by lazy { "* $name *" }        // worked out when first asked for

    inner class Room(val size: Int) {               // knows its house
        function about(): String = "$size m2 in $name"
    }
}

class Loud(val inner: Shape) : Shape by inner {      // does what `inner` does, and more
    function shout() { println("${area()}!") }
}

function twice(own f: (Int) -> Int): (Int) -> Int = { x -> f(f(x)) }

@twice                                              // hands the function to `twice`
function addTen(n: Int): Int = n + 10

function main() {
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
function look(toys: List<String>) { println("I see ${toys.size}") }
function paint(mutate toys: List<String>) { toys.add("red paint") }
function keep(own toys: List<String>) { println("mine now: $toys") }

function main() {
    var toys = ["car"]
    look(toys)           // they look, you keep it
    paint(mutate toys)      // they change it, you keep it
    keep(own toys)       // it is theirs now
}
```
```text
I see 1
mine now: ["car", "red paint"]
```

After `keep(own toys)`, using `toys` is a mistake, and Xoco finds it before the program runs:

```xoco-error use-after-move
function main() {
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
  `for (mutate x in list)`.
- To take a value out of a field that may be `null`, write `field.take()`. It leaves `null` behind.

## 10. When things go wrong

A function that can fail says so with `throws`. Whoever calls it has to decide what to do.

```xoco
function half(n: Int): Int throws String {
    if (n % 2 != 0) throw "$n is odd"
    return n / 2
}

function quarter(n: Int): Int throws String = try half(try half(n))   // pass the problem on

function main() {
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
    function close() { println("closing $name") }
}

function read(n: Int): Int throws Missing {
    if (n == 0) throw Missing("page")
    return n
}
function check(n: Int): Int throws Broken {
    if (n > 5) throw Broken(n)
    return n
}

function main() {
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

A function that can fail in two ways names both: `function load(): Int throws Missing, Broken`. Whoever
calls it catches them one by one, as above, or with one `catch (e)`. `catch (e: Missing | Broken)` takes
care of some of them together.

An object can refuse to be made. Then `init` says what it throws:

```xoco
class Age(int years) {
    init throws String {
        if (years < 0) throw "nobody is $years years old"
    }
}

function main() {
    try {
        println(Age(30).years)
        println(Age(-3).years)
    } catch (e) {
        println(e)
    }
}
```
```text
30
nobody is -3 years old
```

## 11. Do several things at once

```xoco
function slow(n: Int): Int {
    sleep(20)
    return n * 10
}

function main() {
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

Here one task cooks and the other eats. `close` says that nothing more will come, and ends the loop:

```xoco
function main() {
    val line = Channel<String>()
    val cook = spawn {
        for (dish in ["soup", "cake"]) line.send(dish)
        line.close()
    }
    for (dish in line) println("eating $dish")
    cook.wait()
}
```
```text
eating soup
eating cake
```

If you like, `async` writes the `spawn` for you, and `await` the `wait()`:

```xoco
async function slow(n: Int): Int {
    sleep(20)
    return n * 10
}

function main() {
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
function doubles(): Channel<Int> {
    var n = 1
    while (true) {
        yield n
        n *= 2
    }
}

function main() {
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

### What comes with Xoco

Three files are always there: `collections` (chapter 6), `ui` for windows, drawings and 3D (chapter 15),
and `time`, for days and clocks:

```xoco
import time

function main() {
    val d = Date(2026, 12, 24)
    println(d.weekday(), d.plusDays(8), d.format("dd.MM.yyyy"))
    println(d.daysUntil(Date(2027, 1, 1)))
    println(Date.parse("2026-02-30"))
    println(DateTime(d, 23, 30).plusMinutes(45))
}
```
```text
Thursday 2027-01-01 24.12.2026
8
null
2026-12-25 00:15:00
```

`Date.today()` and `DateTime.now()` ask the clock of the computer.

### Libraries

Other people have solved many problems already. `xoco add regex` gets a library that finds patterns
in text. It is made in Rust, but you use it with plain Xoco:

```
import regex

function main() {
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
function half(n: Int): Int = n / 2

test "half of ten" {
    assert(half(10) == 5)
}

test "half of nothing" {
    assert(half(0) == 0, "nothing stays nothing")
}

function main() {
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
| Other ways to write numbers | `255.toString(16)` is `"ff"`, `"ff".toInt(16)` is 255 |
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

`typealias Grid = List<List<Int>>` gives a type a second name. `infix function Int.plus2(o: Int): Int = ...` makes a
function that stands between two values: `3 plus2 4`.

### Functions that are always there

`?` means that you may get `null`. Those that end in *-ed*, such as `sorted`, give a new list; `sort` changes
the list itself.

| For | Functions |
|---|---|
| Any list | `size`, `isEmpty()`, `isNotEmpty()`, `contains(x)` or `x in list`, `indexOf(x)`?, `first()`?, `last()`?, `get(i)`?, `random()`? |
| Changing a list | `add(x)`, `addAll(list)`, `insert(0, x)`, `remove(x)`, `removeAt(0)`, `removeFirst()`?, `removeLast()`?, `removeIf { }`, `clear()`, `swap(0, 1)` |
| Order | `sort()`, `sortBy { }`, `reverse()`, `shuffle()`; as a new list `sorted()`, `sortedDescending()`, `sortedBy { }`, `sortedByDescending { }`, `reversed()`, `shuffled()` |
| Choosing | `filter { }`, `find { }`?, `take(2)`, `drop(2)`, `takeWhile { }`, `distinct()`, `partition { }` |
| Asking | `any { }`, `all { }`, `none { }`, `count { }`, `max()`?, `min()`?, `maxBy { }`?, `minBy { }`? |
| Turning into something else | `map { }`, `mapIndexed { i, x -> }`, `mapNotNull { }`, `flatMap { }`, `flatten()`, `zip(list)`, `chunked(2)`, `windowed(2)`, `joinToString(", ")`, `toSet()` |
| Into one value | `sum()`, `average()`, `sumOf { }`, `fold(0) { total, x -> }`, `reduce { a, b -> }`? |
| Into a map | `groupBy { }`, `associateWith { }`, `associateBy { }`, `toMap()` for pairs |
| Sets | `add(x)`, `remove(x)`, `x in set`, `union(set)`, `intersect(set)`, `minus(set)`, `toList()` |
| Maps | `map[key]`?, `key in map`, `remove(key)`?, `keys`, `values`, `getOrPut(key) { }`, `mapValues { key, value -> }`, `toList()` |
| Text | `size`, `uppercase()`, `lowercase()`, `trim()`, `contains("a")`, `startsWith("a")`, `endsWith("a")`, `indexOf("a")`?, `replace("a", "b")`, `split(",")`, `words()`, `lines()`, `chars()`, `take(2)`, `drop(2)`, `repeat(3)`, `reversed()`, `padStart(3)`, `padEnd(3)`, `toInt()`?, `toFloat()`? |
| Letters | `isDigit()`, `isLetter()`, `isUppercase()`, `uppercase()`, `digit()`?, `code` |
| Int | `abs()`, `pow(2)`, `isEven()`, `isOdd()`, `toFloat()`, `toChar()`, `coerceIn(0, 100)` |
| Float | `abs()`, `pow(2.0)`, `sqrt()`, `round()`, `floor()`, `ceil()`, `roundToInt()`, `toInt()`, `format(2)`, `Float.PI` |

`7 / 2` is `3`, because both are whole numbers. `7 / 2.0` is `3.5`.

### When Xoco says no

These come up most, and all have a short answer:

| What you wrote | Why not | Write |
|---|---|---|
| `val list = [1]`, then `list.add(2)` | `val` never changes | `var list = [1]` |
| `function grow() { age += 1 }` in a class | it changes the object | `mutate function grow() { age += 1 }` |
| `class Dog(age: Int)`, then `age += 1` | what is in the parentheses stays the same | `class Dog(var age: Int)` |
| `list.first() + 1`, `ages["Ann"] + 1` | it might be `null` | `(list.first() ?: 0) + 1` |
| `paint(toys)` for `function paint(mutate toys: ...)` | whoever reads it should see that `toys` changes | `paint(mutate toys)` |
| using `toys` after `keep(own toys)` | it was given away | `keep(toys.clone())` |
| `half(3)` for a function with `throws` | somebody has to deal with the problem | `try { half(3) } catch (e) { 0 }` |
| `"42".toInt()` where an `Int` is needed | the text might not be a number | `"42".toInt() ?: 0` |
| `result = half(3)` in `main` | `main` does not say `throws` | `function main() throws String`, or catch it |
| `list.map { half(it) }` when `half` can fail | inside `{ ... }` nobody deals with the problem | `list.map { try { half(it) } catch (e) { 0 } }` |
| `val all: List<Any> = [Cat(), Dog()]` | there is no `Any` | `val all: List<Animal> = [Cat(), Dog()]` |
| `function half(n: Int): Int` with a `throw` in it | the first line must say so | `function half(n: Int): Int throws String` |

## 15. Windows, drawings and 3D

`import ui` brings three things: `Window` with buttons and fields, `Canvas` for 2D drawings and games,
and `World` for 3D. Nothing has to be installed for them.

### Windows

You draw a window from top to bottom. `next()` shows it and waits until somebody does something.

```xoco
import ui

function main() {
    val w = Window("Counter")
    var n = 0
    while (true) {
        w.clear()
        w.card("Count", "$n")
        w.row {
            w.button("More")
            w.button("Reset", "danger")
        }
        val e = w.next()
        if (e.isClosed()) break
        if (e.pressed("More")) n += 1
        if (e.pressed("Reset")) n = 0
    }
}
```
```text
```

| What | How |
|---|---|
| Text | `heading`, `text`, `small`, `good`, `bad`, `card(label, value)`, `line()`, `link`, `image(path)` |
| Fields | `field(name, label)`, `area`, `password`, `day`, `slider`, `check`, `choice`, `radio`, `colorField`, `file` |
| Things to press | `button(name)`, `tabs(names, open)`, `table(head, rows, pick)` |
| Charts | `lineChart`, `barChart`, `pieChart`, `bar(label, part)` |
| Where things go | `row { }`, `panel(title) { }`, `split({ left }, { rest })`, `color("green")` |
| What happened | `e.pressed(name)`, `e.changed(name)`, `e.text(field)`, `e.number(field)`, `e.isOn(field)`, `e.row()`, `e.isClosed()` |
| Small windows | `say(message)`, `confirm(question)`, `ask(question)`, `notice(message)` |

`w.next(500)` also goes on after half a second when nobody does anything, to show something new.
A test needs no person: `w.press("More")` presses, and `w.page()` is what stands in the window.

```xoco
import ui

function greet(w: Window) {
    w.field("name", "Your name")
    w.button("Hello")
    val e = w.next()
    w.clear()
    w.text("Hello, ${e.text("name")}!")
}

function main() {
    val w = Window("Hello")
    w.press("Hello", ["name": "Ada"])
    greet(w)
    println(w.page())
}
```
```text
Hello, Ada!
```

### Drawings and games

On a `Canvas`, `x` goes to the right and `y` goes down. `frame()` shows the picture and waits for the
next one, 60 times a second, until somebody closes the window.

```xoco
import ui

function main() {
    val g = Canvas("Move me", 600, 400)
    var x = 300.0
    while (g.frame()) {
        if (g.isDown("left")) x -= 5
        if (g.isDown("right")) x += 5
        g.clear("#102030")
        g.setColor("orange")
        g.fillCircle(x, 200, 20)
        g.setColor("white")
        g.drawText("Use the arrow keys", 300, 40, "center")
    }
}
```
```text
```

| What | How |
|---|---|
| Forms | `fillRect`, `drawRect`, `fillCircle`, `drawCircle`, `fillOval`, `drawOval`, `drawLine`, `fillPolygon`, `drawPolygon` |
| Text and pictures | `drawText(text, x, y, align)`, `drawImage(path, x, y)` |
| How it looks | `clear(color)`, `setColor`, `setAlpha`, `setWidth`, `setFont(size)` |
| Turning the paper | `save()`, `translate`, `rotate(degrees)`, `scale`, `restore()` |
| Keys and mouse | `isDown(key)`, `wasPressed(key)`, `mouseX()`, `mouseY()`, `mouseDown()`, `clicked()`, `wheel()` |
| More | `delta()`, `beep(pitch, milliseconds)`, `play(path)`, `close()` |

### 3D

In a `World`, `x` goes to the right, `y` goes **up**, and `z` comes towards you. Shapes stay until you
`remove()` them, so make them once and move them in the loop.

```xoco
import ui

function main() {
    val w = World("Planets")
    w.sky("#05070f")
    w.daylight(0.1)
    val sun = w.sphere(1, "gold")
    sun.setGlow(1)
    w.lamp("white", 3)
    val earth = w.sphere(0.4, "dodgerblue")
    val moon = w.sphere(0.12, "silver")
    moon.attachTo(earth)
    moon.moveTo(0.8, 0, 0)
    w.camera(0, 4, 8)
    w.orbit()                       // the mouse turns it
    var time = 0.0
    while (w.frame()) {
        time += w.delta()
        earth.moveTo(time.cos() * 3, 0, time.sin() * 3)
        earth.turn(0, 2, 0)
    }
    println(earth.distance(sun).format(1))
}
```
```text
3.0
```

| What | How |
|---|---|
| Shapes | `box`, `sphere`, `cylinder`, `cone`, `ring`, `ground`, `mesh(points, corners)`, `model("ship.obj")`, `group()` |
| Moving | `moveTo`, `move`, `turnTo`, `turn`, `forward`, `resize`, `stretch`, `attachTo(other)` |
| Looks | `setColor`, `setPicture(path)`, `setShine`, `setGlow`, `setAlpha`, `hide()`, `show()` |
| Light | `sun(x, y, z, bright)` with shadows, `lamp(color, bright)`, `daylight`, `sky`, `fog` |
| Looking | `camera(x, y, z, atX, atY, atZ)`, `lens(degrees)`, `orbit()` |
| Playing | `touches(other)`, `distance(other)`, `w.clicked() && w.hit(shape)`, and keys and mouse as in 2D |

`drawText` and the other drawing functions work in a `World` too: they draw on the glass in front of it.

Bigger programs are in the [examples](../examples/) folder. The exact rules are in
[DESIGN.md](DESIGN.md).
