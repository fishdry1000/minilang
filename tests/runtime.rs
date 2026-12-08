use std::{
    fs, io,
    path::Path,
    process::{Command, Output},
};

fn run(path: impl AsRef<Path>) -> io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_minilang"))
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join(path))
        .output()
}

fn assert_stdout(output: Output, expected: &str) {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8(output.stdout).unwrap(), expected);
}

#[test]
fn shadowing_rhs_uses_the_previous_binding() {
    let path = std::env::temp_dir().join(format!("minilang-{}-shadowing.mini", std::process::id()));
    fs::write(&path, "a = 10, a = a + 1, print a").unwrap();
    let result = run(&path);
    fs::remove_file(path).unwrap();
    assert_stdout(result.unwrap(), "11\n");
}

#[test]
fn recursive_closures_keep_the_binding_from_their_own_call() {
    assert_stdout(run("tests/fixtures/recursion.mini").unwrap(), "1\n2\n1\n");
}

#[test]
fn reentrant_calls_keep_the_callers_parameters() {
    assert_stdout(run("tests/fixtures/reentry.mini").unwrap(), "2\n1\n");
}

#[test]
fn recursive_tuples_can_retain_their_own_binding() {
    assert_stdout(run("examples/infinity.mini").unwrap(), "1000\n");
}

#[test]
fn print_stays_polymorphic_as_a_function_value() {
    assert_stdout(
        run("tests/fixtures/polymorphic_print.mini").unwrap(),
        "4608308318706860032\n1.25\n3.5\n4\n2.75\n99\n1.5\n7\n6.25\n8\n9\n2.5\n",
    );
}

#[test]
fn arithmetic_supports_integers_and_floats_through_generic_functions() {
    assert_stdout(
        run("tests/fixtures/polymorphic_arithmetic.mini").unwrap(),
        "7\n-3\n12\n-2\n3.75\n-1.5\n3\n2.5\n8\n-3.5\n",
    );
}
