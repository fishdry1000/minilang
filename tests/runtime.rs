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

fn run_source(name: &str, source: &str) -> Output {
    let path = std::env::temp_dir().join(format!("minilang-{}-{name}.mini", std::process::id()));
    fs::write(&path, source).unwrap();
    let result = run(&path);
    fs::remove_file(path).unwrap();
    result.unwrap()
}

#[test]
fn shadowing_rhs_uses_the_previous_binding() {
    let output = run_source("shadowing", "a = 10, a = a + 1, print a");
    assert_stdout(output, "11\n");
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
fn higher_order_application_dispatches_to_arrows_tuples_and_unions() {
    let output = run_source(
        "higher-order-application",
        r#"
        make = () -> (print 1, (f, x) -> f x),
        (_, apply) = make(),
        invoke = (g, args) -> g args,
        inc = x -> x + 1,
        t = (inc, x -> (x, x)),
        u = (| (x -> x * 2)),
        print(apply(inc, 5)),
        print(apply(t, (10 |))),
        (a, b) = invoke(apply, (t, (| 20))),
        print a, print b,
        print(apply(u, (10, 20)))
        "#,
    );
    assert_stdout(output, "1\n6\n11\n20\n20\n40\n");
}

#[test]
fn an_unselected_tuple_closure_can_keep_its_generic_call_constraint() {
    let output = run_source(
        "unselected-closure",
        "t = (x -> x (| 3), x -> x + 3), print(t (| 7))",
    );
    assert_stdout(output, "10\n");
}

#[test]
fn earlier_calls_are_solved_before_generalizing_the_next_binding() {
    let output = run_source(
        "before-next-binding",
        "print 0, id = x -> x, print(id 1), (a, b) = id (2, 3), print a, print b",
    );
    assert_stdout(output, "0\n1\n2\n3\n");
}

#[test]
fn one_tuple_parameter_can_be_called_at_two_indices() {
    let output = run_source(
        "two-indices",
        r#"
        both = f -> (call = x -> f x, call (10 |), call (| 20)),
        (_, a, (b, c)) = both (x -> x + 1, x -> (x, x)),
        print a, print b, print c
        "#,
    );
    assert_stdout(output, "11\n20\n20\n");
}

#[test]
fn nested_dispatch_evaluates_each_operand_once() {
    let output = run_source(
        "nested-dispatch",
        r#"
        make_tuple = _ -> ((7, x -> x * 2), 8),
        make_union = _ -> ((| 20) |),
        print((make_tuple (print 2)) (make_union (print 1)))
        "#,
    );
    assert_stdout(output, "1\n2\n40\n");
}
