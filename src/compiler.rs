use std::{
    collections::{HashMap, HashSet},
    fmt,
};

use crate::{
    error::CompileError,
    lexer::Const,
    parser::{AST, ASTKind},
};

#[derive(Debug)]
pub enum Code {
    Call,
    Push(Literal),
    Load(String),
    Store(String),
    Pack(usize),
    Unpack,

    Add,
    Mul,
    Sub,
    Dev,
}

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Code::Call => write!(f, "call"),
            Code::Push(v) => write!(f, "push   {v}"),
            Code::Load(v) => write!(f, "load   {v}"),
            Code::Store(v) => write!(f, "store  {v}"),
            Code::Pack(v) => write!(f, "pack   {v}"),
            Code::Unpack => write!(f, "unpack"),

            Code::Add => write!(f, "add"),
            Code::Mul => write!(f, "mul"),
            Code::Sub => write!(f, "sub"),
            Code::Dev => write!(f, "dev"),
        }
    }
}

#[derive(Debug)]
pub enum Literal {
    Int(i64),
    String(String),
    Float(f64),
    Function(String),
}

impl fmt::Display for Literal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Literal::Int(i) => write!(f, "i {i}"),
            Literal::String(s) => write!(f, "s {s}"),
            Literal::Float(fl) => write!(f, "f {fl}"),
            Literal::Function(label) => write!(f, "fn {label}"),
        }
    }
}

pub struct ByteCode(HashMap<String, Vec<Code>>);

impl ByteCode {
    fn new() -> Self {
        ByteCode(HashMap::new())
    }
}

impl fmt::Display for ByteCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (k, v) in self.0.iter() {
            writeln!(f, "{k}:")?;
            for c in v {
                writeln!(f, "    {c}")?
            }
        }
        Ok(())
    }
}

#[derive(Debug)]
pub enum CompilableAST {
    Call { left: Box<Self>, right: Box<Self> },
    Transform { from: Pattern, to: Box<Self> },
    Const(Const),
    Tuple(Vec<Self>),
    Pattern(Pattern),
    Bind { pattern: Pattern, value: Box<Self> },
}

#[derive(Debug)]
pub enum Pattern {
    Tuple(Vec<Self>),
    Name(String),
}

struct Compiler {
    byte_code: ByteCode,
    next_register: usize,
}

fn builtin_instruction(s: &str) -> Option<Code> {
    Some(match s {
        "+" => Code::Add,
        "*" => Code::Mul,
        "-" => Code::Sub,
        "/" => Code::Dev,
        _ => return None,
    })
}

impl Compiler {
    fn new_function(&mut self, instructions: Vec<Code>) -> String {
        let label = format!("func_{}", self.byte_code.0.len() - 1);
        self.byte_code.0.insert(label.clone(), instructions);
        label
    }

    fn emit(&mut self, function: &str, code: Code) {
        self.byte_code.0.get_mut(function).unwrap().push(code);
    }

    fn new_register(&mut self) -> String {
        let register = format!("reg{}", self.next_register);
        self.next_register += 1;
        register
    }

    fn emit_function_value(&mut self, function: &str, label: String, captures: &[String]) {
        self.emit(function, Code::Push(Literal::Function(label)));
        for register in captures {
            self.emit(function, Code::Load(register.clone()));
        }
        self.emit(function, Code::Pack(captures.len()));
        self.emit(function, Code::Pack(2));
    }

    fn bind(&mut self, pattern: Pattern, function: &str, names: &mut HashMap<String, String>) {
        match pattern {
            Pattern::Tuple(patterns) => {
                self.emit(function, Code::Unpack);
                for pattern in patterns {
                    self.bind(pattern, function, names);
                }
            }
            Pattern::Name(name) => {
                let register = self.new_register();
                names.insert(name, register.clone());
                self.emit(function, Code::Store(register));
            }
        }
    }

    // Every expression leaves one value on the stack.
    fn compile_ast(
        &mut self,
        ast: CompilableAST,
        function: &str,
        names: &mut HashMap<String, String>,
    ) -> Result<(), CompileError> {
        Ok(match ast {
            CompilableAST::Call { left, right } => {
                let builtin = match left.as_ref() {
                    CompilableAST::Const(Const::Name(name)) if !names.contains_key(name) => {
                        builtin_instruction(name)
                    }
                    _ => None,
                };
                if let Some(instruction) = builtin {
                    self.compile_ast(*right, function, names)?;
                    self.emit(function, Code::Unpack);
                    self.emit(function, instruction);
                    return Ok(());
                }
                if matches!(
                    left.as_ref(),
                    CompilableAST::Const(Const::Int(_) | Const::Float(_) | Const::Str(_))
                        | CompilableAST::Tuple(_)
                        | CompilableAST::Bind { .. }
                ) {
                    return Err(CompileError::NotCallable(*left));
                }
                self.compile_ast(*left, function, names)?;
                let callee = self.new_register();
                self.emit(function, Code::Store(callee.clone()));
                self.compile_ast(*right, function, names)?;
                self.emit(function, Code::Load(callee));
                self.emit(function, Code::Unpack);
                self.emit(function, Code::Call);
            }
            CompilableAST::Transform { from, to } => {
                let label = self.new_function(vec![Code::Unpack]);
                let mut local_names = names.clone();
                self.bind(from, &label, &mut local_names);
                self.compile_ast(*to, &label, &mut local_names)?;
                let instructions = self.byte_code.0.get_mut(&label).unwrap();
                let captures = captured_registers(instructions, names);
                // Bind the captures immediately after unpacking them, before the explicit argument.
                instructions.splice(1..1, captures.iter().cloned().map(Code::Store));
                self.emit_function_value(function, label, &captures);
            }
            CompilableAST::Const(c) => match c {
                Const::Int(i) => self.emit(function, Code::Push(Literal::Int(i))),
                Const::Float(f) => self.emit(function, Code::Push(Literal::Float(f))),
                Const::Str(string) => self.emit(function, Code::Push(Literal::String(string))),
                Const::Name(name) => match names.get(&name) {
                    Some(register) => self.emit(function, Code::Load(register.clone())),
                    None => {
                        let instruction =
                            builtin_instruction(&name).ok_or(CompileError::NameNotBound(name))?;
                        let label =
                            self.new_function(vec![Code::Unpack, Code::Unpack, instruction]);
                        self.emit_function_value(function, label, &[]);
                    }
                },
            },
            CompilableAST::Tuple(items) => {
                let len = items.len();
                for item in items {
                    self.compile_ast(item, function, names)?;
                }
                self.emit(function, Code::Pack(len));
            }
            CompilableAST::Pattern(_) => return Err(CompileError::PatternError),
            CompilableAST::Bind { pattern, value } => {
                self.compile_ast(*value, function, names)?;
                self.bind(pattern, function, names);
                self.emit(function, Code::Pack(0));
            }
        })
    }
}

fn captured_registers(instructions: &[Code], names: &HashMap<String, String>) -> Vec<String> {
    let outer_registers: HashSet<_> = names.values().collect();
    instructions
        .iter()
        .filter_map(|instruction| match instruction {
            Code::Load(register) if outer_registers.contains(register) => Some(register.clone()),
            _ => None,
        })
        .collect()
}

pub fn compile(code: AST) -> Result<ByteCode, CompileError> {
    let mut compiler = Compiler {
        byte_code: ByteCode::new(),
        next_register: 0,
    };
    compiler.byte_code.0.insert("main".into(), Vec::new());
    compiler.compile_ast(build(code)?, "main", &mut HashMap::new())?;
    Ok(compiler.byte_code)
}

fn build_pattern(code: AST) -> Result<Pattern, CompileError> {
    Ok(match code.value {
        ASTKind::Const(Const::Name(n)) => Pattern::Name(n),
        ASTKind::Tuple(t) => Pattern::Tuple(
            t.into_iter()
                .map(|t| build_pattern(t))
                .collect::<Result<_, _>>()?,
        ),
        _ => return Err(CompileError::PatternError),
    })
}

fn with_builtins(
    code: AST,
    default: impl FnOnce(AST) -> Result<CompilableAST, CompileError>,
) -> Result<CompilableAST, CompileError> {
    let ASTKind::Call { left, right } = code.value else {
        return default(code);
    };

    if let ASTKind::Const(Const::Name(name)) = &left.value {
        match name.as_str() {
            "$" => return build_pattern(*right).map(CompilableAST::Pattern),
            "->" => match right.value {
                ASTKind::Tuple(vec) if vec.len() == 2 => {
                    let [from, to] = vec.try_into().unwrap();
                    return Ok(CompilableAST::Transform {
                        from: build_pattern(from)?,
                        to: Box::new(build(to)?),
                    });
                }
                _ => {
                    return Err(CompileError::UnexpectTypeError {
                        received: right.value,
                    });
                }
            },
            "=" => match right.value {
                ASTKind::Tuple(vec) if vec.len() == 2 => {
                    let [left, right] = vec.try_into().unwrap();
                    return Ok(CompilableAST::Bind {
                        pattern: build_pattern(left)?,
                        value: Box::new(build(right)?),
                    });
                }
                _ => {
                    return Err(CompileError::UnexpectTypeError {
                        received: right.value,
                    });
                }
            },
            _ => {}
        }
    }

    default(AST {
        value: ASTKind::Call { left, right },
        span: code.span,
    })
}

fn build(code: AST) -> Result<CompilableAST, CompileError> {
    with_builtins(code, |code| {
        Ok(match code.value {
            ASTKind::Call { left, right } => CompilableAST::Call {
                left: Box::new(build(*left)?),
                right: Box::new(build(*right)?),
            },
            ASTKind::Const(c) => CompilableAST::Const(c),
            ASTKind::Tuple(asts) => CompilableAST::Tuple(
                asts.into_iter()
                    .map(|ast| build(ast))
                    .collect::<Result<_, _>>()?,
            ),
            ASTKind::Union(_) => todo!(),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{lexer, parser};

    fn compile_source(source: &str) -> Result<ByteCode, CompileError> {
        compile(parser::parse(lexer::tokenize(source).unwrap()).unwrap())
    }

    #[test]
    fn compiles_named_function_call_with_arithmetic_body() {
        let byte_code = compile_source("add = (x, y) -> x + y, add(1, 2)").unwrap();
        assert!(matches!(
            byte_code.0["main"].as_slice(),
            [Code::Push(Literal::Function(label)), Code::Pack(0), Code::Pack(2),
             Code::Store(binding), Code::Pack(0), Code::Load(callee), Code::Store(temp),
             Code::Push(Literal::Int(1)), Code::Push(Literal::Int(2)), Code::Pack(2),
             Code::Load(saved), Code::Unpack, Code::Call, Code::Pack(2)]
                if label == "func_0" && binding == callee && temp == saved && temp != binding
        ));
        assert!(matches!(
            byte_code.0["func_0"].as_slice(),
            [Code::Unpack, Code::Unpack, Code::Store(x), Code::Store(y), Code::Load(left), Code::Load(right), Code::Pack(2), Code::Unpack, Code::Add]
                if x == left && y == right && x != y
        ));
    }

    #[test]
    fn directly_calls_an_anonymous_function() {
        let byte_code = compile_source("(x -> x)(42)").unwrap();
        assert!(matches!(
            byte_code.0["main"].as_slice(),
            [Code::Push(Literal::Function(label)), Code::Pack(0), Code::Pack(2),
             Code::Store(temp), Code::Push(Literal::Int(42)), Code::Load(saved), Code::Unpack, Code::Call]
                if label == "func_0" && temp == saved
        ));
    }

    #[test]
    fn calls_named_and_anonymous_functions_passed_as_arguments() {
        let byte_code = compile_source(
            "apply = (f, x) -> f(x), inc = n -> n + 1, apply(inc, 41), apply(n -> n, 42)",
        )
        .unwrap();
        assert!(matches!(
            byte_code.0["func_0"].as_slice(),
            [Code::Unpack, Code::Unpack, Code::Store(f), Code::Store(x), Code::Load(callee),
             Code::Store(temp), Code::Load(argument), Code::Load(saved_callee), Code::Unpack, Code::Call]
                if f == callee && x == argument && temp == saved_callee && f != x && temp != f && temp != x
        ));
        assert!(matches!(
            byte_code.0["main"].as_slice(),
            [
                Code::Push(Literal::Function(apply)), Code::Pack(0), Code::Pack(2),
                Code::Store(apply_binding), Code::Pack(0),
                Code::Push(Literal::Function(inc)), Code::Pack(0), Code::Pack(2),
                Code::Store(inc_binding), Code::Pack(0),
                Code::Load(first_callee), Code::Store(first_temp), Code::Load(first_arg),
                Code::Push(Literal::Int(41)), Code::Pack(2), Code::Load(first_saved), Code::Unpack, Code::Call,
                Code::Load(second_callee), Code::Store(second_temp),
                Code::Push(Literal::Function(identity)), Code::Pack(0), Code::Pack(2),
                Code::Push(Literal::Int(42)), Code::Pack(2), Code::Load(second_saved), Code::Unpack, Code::Call, Code::Pack(4),
            ] if apply == "func_0" && inc == "func_1" && identity == "func_2"
                && apply_binding == first_callee && apply_binding == second_callee && inc_binding == first_arg
                && first_temp == first_saved && second_temp == second_saved
        ));
    }

    #[test]
    fn passes_transitive_captures_as_hidden_arguments() {
        let byte_code = compile_source(
            "make = (x, z) -> () -> y -> x + y - z, apply = (f, x) -> f(x), apply(make(5, 3)(), 40)",
        )
        .unwrap();
        let outer = &byte_code.0["func_0"];
        let middle = &byte_code.0["func_1"];
        let inner = &byte_code.0["func_2"];
        assert!(matches!(
            (outer.as_slice(), middle.as_slice(), inner.as_slice()),
            (
                [Code::Unpack, Code::Unpack, Code::Store(x), Code::Store(z), Code::Push(Literal::Function(middle_label)), Code::Load(outer_x), Code::Load(outer_z), Code::Pack(2), Code::Pack(2)],
                [Code::Unpack, Code::Store(middle_x), Code::Store(middle_z), Code::Unpack, Code::Push(Literal::Function(inner_label)), Code::Load(forwarded_x), Code::Load(forwarded_z), Code::Pack(2), Code::Pack(2)],
                [Code::Unpack, Code::Store(inner_x), Code::Store(inner_z), Code::Store(y), Code::Load(body_x), Code::Load(body_y), ..],
            ) if middle_label == "func_1" && inner_label == "func_2"
                && [outer_x, middle_x, forwarded_x, inner_x, body_x].iter().all(|register| *register == x)
                && [outer_z, middle_z, forwarded_z, inner_z].iter().all(|register| *register == z)
                && y == body_y && x != z && y != x && y != z
        ));
        assert!(matches!(
            &byte_code.0["main"][10..],
            [Code::Load(_), Code::Store(apply_temp), Code::Load(_), Code::Store(make_temp),
             Code::Push(Literal::Int(5)), Code::Push(Literal::Int(3)), Code::Pack(2),
             Code::Load(make_saved), Code::Unpack, Code::Call,
             Code::Store(result_temp), Code::Pack(0), Code::Load(result_saved), Code::Unpack, Code::Call,
             Code::Push(Literal::Int(40)), Code::Pack(2), Code::Load(apply_saved), Code::Unpack,
             Code::Call, Code::Pack(3)]
                if apply_temp == apply_saved && make_temp == make_saved && result_temp == result_saved
        ));
    }

    #[test]
    fn propagates_errors_in_tuple_elements() {
        assert!(matches!(
            compile_source("1, 2(3)"),
            Err(CompileError::NotCallable(_))
        ));
        assert!(matches!(
            compile_source("f = x -> x, x"),
            Err(CompileError::NameNotBound(name)) if name == "x"
        ));
    }
}
