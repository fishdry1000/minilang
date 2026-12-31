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
fn qualified_calls_and_directional_dispatch_work_through_apply() {
    assert_stdout(
        run("tests/fixtures/call.mini").unwrap(),
        "1\n2\n42\n42\n7\n7\n20\n30\n101\n",
    );
}

#[test]
fn call_signatures_survive_returns_containers_and_captures() {
    assert_stdout(
        run("tests/fixtures/signatures.mini").unwrap(),
        "11\n22\n33\n44\n44\n55\n",
    );
}

#[test]
fn blocks_evaluate_in_order_and_return_the_last_value() {
    assert_stdout(
        run("tests/fixtures/blocks.mini").unwrap(),
        "1\n2\n3\n42\n42\n4\n5\n",
    );
}

#[test]
fn sharing_type_results_preserves_runtime_calls() {
    assert_stdout(
        run("tests/fixtures/call_graph.mini").unwrap(),
        "1\n2\n2\n3\n3\n42\n",
    );
}

#[test]
fn infix_continuations_work_in_files_and_blocks() {
    assert_stdout(run("tests/fixtures/continuations.mini").unwrap(), "42\n7\n");
}
