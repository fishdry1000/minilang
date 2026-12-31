use std::{
    fs,
    io::{self, Write},
    path::Path,
    process::{Command, Output, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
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

fn run_source(source: &str, input: &str) -> Output {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let path = std::env::temp_dir().join(format!(
        "minilang-{}-{}.mini",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::write(&path, source).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_minilang"))
        .arg(&path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    fs::remove_file(path).unwrap();
    output
}

#[test]
fn shadowing_rhs_uses_the_previous_binding() {
    assert_stdout(run_source("a = 10, a = a + 1, print a", ""), "11\n");
}

#[test]
fn recursive_closures_keep_the_binding_from_their_own_call() {
    assert_stdout(run("tests/fixtures/recursion.mini").unwrap(), "121\n");
}

#[test]
fn reentrant_calls_keep_the_callers_parameters() {
    assert_stdout(run("tests/fixtures/reentry.mini").unwrap(), "21\n");
}

#[test]
fn recursive_tuples_can_retain_their_own_binding() {
    assert_stdout(run("examples/infinity.mini").unwrap(), "1000\n");
}

#[test]
fn qualified_calls_and_directional_dispatch_work_through_apply() {
    assert_stdout(run("tests/fixtures/call.mini").unwrap(), "192\n");
}

#[test]
fn call_signatures_survive_returns_containers_and_captures() {
    assert_stdout(run("tests/fixtures/signatures.mini").unwrap(), "209\n");
}

#[test]
fn blocks_only_demand_the_last_value() {
    assert_stdout(run("tests/fixtures/blocks.mini").unwrap(), "5\n");
}

#[test]
fn sharing_type_results_preserves_runtime_calls() {
    assert_stdout(run("tests/fixtures/call_graph.mini").unwrap(), "47\n");
}

#[test]
fn infix_continuations_work_in_files_and_blocks() {
    assert_stdout(run("tests/fixtures/continuations.mini").unwrap(), "49\n");
}

#[test]
fn only_demanded_expressions_run() {
    for source in [
        "unused = read, print 1, print 42",
        "ignore = x -> 42, print (ignore (1 / 0))",
        "ignore = () -> 42, print (ignore ((x -> ()) (1 / 0)))",
        "((a, b), c) = ((42, read), read), print a",
        "print ((x -> 42, x -> read) (read |))",
        "print (((x -> x) |) (42, read))",
        "x = x + 1, print 42",
        "t = { (a, b) = t, t }, print (((x -> 42) |) t)",
        "true = (() |), if = b -> t -> f -> (() -> t, () -> f) b, print (if true 42 read)",
    ] {
        assert_stdout(run_source(source, ""), "42\n");
    }
    assert_stdout(run_source("pure (print 1, read)", ""), "");
}

#[test]
fn input_is_shared_by_binding_argument_and_capture() {
    for source in [
        "read >>= x -> print (x + x)",
        "double = x -> x + x, read >>= x -> print (double x)",
        "read >>= x -> { f = () -> x, print (f() + f()) }",
        "pair = x -> (x, x), read >>= n -> { (a, b) = pair n, print (a + b) }",
    ] {
        assert_stdout(run_source(source, "21\n"), "42\n");
    }
}

#[test]
fn reusing_an_input_action_reads_again() {
    for source in [
        "read >>= a -> read >>= b -> print (a - b)",
        "r = read, r >>= a -> r >>= b -> print (a - b)",
        "f = () -> read, f() >>= a -> f() >>= b -> print (a - b)",
    ] {
        assert_stdout(run_source(source, "40\n-2\n"), "42\n");
    }
}

#[test]
fn demand_errors_are_reported() {
    for (source, input, error) in [
        ("read", "", "end of input"),
        ("read >>= print", "abc\n", "expected an integer"),
        ("x = x + 1, print x", "", "cyclic demand"),
        ("print (1 / 0)", "", "division by zero"),
        ("read ()", "", "mismatched type"),
    ] {
        let output = run_source(source, input);
        assert!(!output.status.success());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(error), "{source}: {stderr}");
    }
}

#[test]
fn sequence_orders_effects_and_returns_the_right_value() {
    let source = "trace = x -> print x; pure (x + 1)
        print 1; // continue
        { print 2
            ; trace 3 } >>= n ->
        print n;
        read
            >>= print";
    assert_stdout(run_source(source, "5\n"), "1\n2\n3\n4\n5\n");
}

#[test]
fn shared_actions_replay_but_unused_actions_stay_lazy() {
    let source = "unused = print 0; read
        p = print 1
        p;p;p;
        pure (print 2, read)";
    assert_stdout(run_source(source, ""), "1\n1\n1\n");
    assert_stdout(run_source("pure (1 / 0)", ""), "");
    assert_stdout(run_source("pure (print 7) >>= x -> x;x", ""), "7\n7\n");
    assert_stdout(run_source("r = read, r;r;r >>= print", "1\n2\n3\n"), "3\n");
}

#[test]
fn sequence_can_be_passed_as_a_polymorphic_function() {
    let source = "seq = (;)
        seq (print 1, pure (x -> x)) >>= f ->
        seq (pure 2, print (f 42))";
    assert_stdout(run_source(source, ""), "1\n42\n");
}

#[test]
fn entry_interprets_structural_actions_and_checks_the_whole_chain() {
    assert_stdout(
        run_source("(| (1, (| | (x -> (| (x, (() | |)) |)))) |)", "2\n"),
        "1\n2\n",
    );
    for source in [
        "42",
        "(1 |)",
        "(| 1 |)",
        "(| | 1)",
        "print read",
        "print 1.25",
        "read + 1",
        "print 1; 2",
        "print 1; read >>= x -> x + 1",
        "print 1; read >>= x -> print (x 2)",
    ] {
        let output = run_source(source, "");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            !output.status.success() && output.stdout.is_empty(),
            "{source}"
        );
        assert!(
            stderr.contains("expected an IO action") || stderr.contains("mismatched type"),
            "{source}: {stderr}"
        );
    }
}

#[test]
fn input_continuations_can_return_multiple_actions() {
    let source = "main =
        print 100;
        read >>= x ->
        read >>= y ->
        print (x + y);
        print (x - y)
        main";
    assert_stdout(run_source(source, "40\n2\n"), "100\n42\n38\n");
}

#[test]
fn recursive_io_reuses_the_input_action_until_eof() {
    let output = run_source("echo = read >>= x -> print x; echo, echo", "10\n20\n");
    assert_eq!(output.stdout, b"10\n20\n");
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("end of input"));
}

#[test]
fn signed_integer_comparisons_cover_order_and_equality() {
    for (op, expected) in [
        ("==", "0\n1\n0\n"),
        ("!=", "1\n0\n1\n"),
        ("<", "1\n0\n0\n"),
        ("<=", "1\n1\n0\n"),
        (">", "0\n0\n1\n"),
        (">=", "0\n1\n1\n"),
    ] {
        let source = format!(
            "test = x -> print (if (x {op} 2 * 3 - 6) 1 0)
             test (0 - 1); test 0; test 1"
        );
        assert_stdout(run_source(&source, ""), expected);
    }
}

#[test]
fn nested_if_accepts_blocks_and_runtime_input() {
    let source = include_str!("../examples/if.mini");
    for (input, expected) in [("-42\n", "-1\n"), ("0\n", "0\n"), ("42\n", "1\n")] {
        assert_stdout(run_source(source, input), expected);
    }
}

#[test]
fn if_only_demands_the_selected_branch() {
    let source = "read >>= n -> if (n == 0) {
        print 9
    } {
        print (42 / n)
    }";
    assert_stdout(run_source(source, "0\n"), "9\n");
    assert_stdout(run_source(source, "6\n"), "7\n");
    let factorial = "f = n -> if (n == 0) 1 (n * f (n - 1)), print (f 5)";
    assert_stdout(run_source(factorial, ""), "120\n");
}

#[test]
fn booleans_and_if_are_first_class() {
    let source = "not = b -> if b false true
        choose = if (not (2 > 3))
        print (choose 42 0);
        print ((() -> 1, () -> 2) (3 < 2));
        print (if (() |) 3 4);
        print (if (| ()) 3 4)";
    assert_stdout(run_source(source, ""), "42\n2\n3\n4\n");
}

#[test]
fn dynamic_conditions_type_check_both_branches() {
    for source in [
        "print (if 1 2 3)",
        "print (if (1 == 1) 42 1.25)",
        "pure (1 < 1.25)",
        "pure (true == false)",
        "print ((() -> 1, 2) (1 < 2))",
        "if (1 < 2) (print 1) (print 1.25)",
    ] {
        let output = run_source(source, "");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            !output.status.success() && output.stdout.is_empty(),
            "{source}"
        );
        assert!(stderr.contains("mismatched type"), "{source}: {stderr}");
    }
}
