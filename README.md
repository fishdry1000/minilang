MiniLang (仮)
---

同像、静态类型、简单的语言（存疑）

积极开发中（存疑）

目标语法：

```mini
a = 1
b = 2
add = (x, y) -> x + y
add(a, b) // 3
```

```mini
Point = struct$(x: Int, y: Int)
x = Point(2, 4)
y = Point(3, 5)
dot = (Point(ax = x, ay = y), Point(bx = x, by = y)) -> ax * bx + ay * by
dot(x, y) // 26
```

```mini
Bool = () | ()
false: Bool = #0 ()
true: Bool = #1 ()

if = (b: Bool) -> t -> () -> f -> (_0 -> t() | _1 -> f()) b
else = ()

result = if true {
    "ok!!"
} else {
    "no!!"
}
// result == "ok!!"
```

```mini
Option = T -> (() | T)
or = (a: Option T, b: Option T) -> (_0 -> b | _1 -> a) a

or(#0 (), #1 42)     // #1 42

Some = #1
None = #0 ()
or(Some "some", None) // #1 "some"
```
