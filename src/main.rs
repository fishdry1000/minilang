use anyhow::anyhow;
use minilang::{compiler, lexer, parser, vm};
use std::fs;

fn main() -> anyhow::Result<()> {
    let arg = std::env::args()
        .skip(1)
        .next()
        .ok_or(anyhow!("expect path"))?;
    let content = fs::read_to_string(arg)?;

    let tokens = lexer::tokenize(&content)?;

    let ast = parser::parse(tokens)?;
    // println!("{ast:?}");

    let compiled = compiler::compile(ast)?;
    // println!("{compiled}");

    vm::run(&compiled)?;

    Ok(())
}
