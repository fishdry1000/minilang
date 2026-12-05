mod algorithm;
mod compiler;
mod error;
mod lexer;
mod parser;
mod type_checker;
mod vm;
use std::fs;

fn main() -> anyhow::Result<()> {
    let content = fs::read_to_string("examples/add.mini")?;

    let tokens = lexer::tokenize(&content)?;

    let ast = parser::parse(tokens)?;

    // println!("{ast:?}");
    // println!("================================================");

    let compiled = compiler::compile(ast)?;

    // println!("{compiled}");

    // let typed_ast = type_checker::check(&ast, &content)?;

    // println!("{typed_ast:#?}");

    vm::run(&compiled)?;

    Ok(())
}
