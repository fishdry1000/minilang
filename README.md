MiniLang (仮)
---

同像、静态类型、简单的语言（存疑）

积极开发中（存疑）

### 调用约束

表达式 `f x` 产生约束 `Call(F, X, R)`，其中 `R` 是结果类型。编译器在构造函数时把暂时无法确定的调用保存在函数的调用签名中，调用时再检查。顶层仍无法求解的调用会报错。一个参数可以有多个调用约束。

```mini
id = x -> x,
use = f -> (f 1, f 1.25),
apply = f -> x -> f x,
(a, b) = apply use id,
print a  // 1
```

这里 `a` 是整数，`b` 是浮点数。传入 `x -> x + 1` 会编译失败，因为整数加法不能接受第二次调用的浮点参数。

函数的调用签名随值传递。每次调用都会为局部类型变量创建新实例，闭包捕获的类型仍与外层共享。函数作为返回值或放在元组、联合里时，都不需要先绑定到名字。

```mini
make = () -> (x -> x),
use = f -> (f 1, f 1.25),
(a, b) = use (make ()),
print a  // 1
```

统一两个多态函数的类型时，编译器按结构比较签名和调用约束。局部类型变量可以重命名，但必须保持一一对应。例如，`x -> x` 和 `y -> y` 的类型等价，`x -> x` 和 `y -> 1` 的类型不同。闭包捕获的类型由外层统一。

直接递归调用与当前调用共享参数和结果类型。把函数自身作为值返回时，返回值保留原来的多态签名。

等长的元组与联合可以相互调用。两个方向都由联合携带的值调用对应的元组元素。

```mini
p = (10, 20),
inc = x -> x + 1,
u = (| inc),
print (p u),  // 21
print (u p)   // 21
```

### 目标语法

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
false: Bool = | ()
true: Bool  = () |

if = (b: Bool) -> t -> () -> f -> (_ -> t(), _ -> f()) b
else = ()

result = if true {
    "ok!!"
} else {
    "no!!"
}
// result == "ok!!"
```

```mini
Option = T -> (T | ())
or = (a: Option T, b: Option T) -> (_ -> a, _ -> b) a

or((| ()), (42 |))     // (42 |)

Some = s -> (s |)
None = (| ())
or(Some "some", None)  // ("some" |)
```
