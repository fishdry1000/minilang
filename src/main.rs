mod algorithm;
mod error;
mod ir;
mod lexer;
mod parser;
mod runner;
mod type_checker;
use std::{env, fs};

fn main() -> anyhow::Result<()> {
    let path = env::args_os()
        .nth(1)
        .unwrap_or_else(|| "examples/add.mini".into());
    let content = fs::read_to_string(path)?;
    let tokens = lexer::tokenize(&content)?;
    let ast = parser::parse(tokens)?;
    let typed_ast = type_checker::check(&ast)?;
    let program = ir::lower(&typed_ast);
    println!("{}", runner::run(&program)?);

    Ok(())
}
