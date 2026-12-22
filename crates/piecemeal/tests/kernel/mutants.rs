use super::session;
use crate::support::top;
use std::fs;
use std::path::Path;
use std::process::{Command, Output};
use std::sync::Mutex;
use tempfile::TempDir;

type Mutant = (&'static str, &'static str, &'static str, &'static str);

const PROVED: [Mutant; 34] = [
    (
        "closure ignores grants",
        "Piecemeal/Closure.lean",
        "closure (extend paths edge) (edges.erase edge)",
        "closure paths (edges.erase edge)",
    ),
    (
        "trail skips its predecessor",
        "Piecemeal/Closure.lean",
        "source.map Trail.reversedNodes",
        "source.map Trail.previous",
    ),
    (
        "an added grant is dropped",
        "Piecemeal/Step.lean",
        "(edges.filter",
        "((edges.drop 1).filter",
    ),
    (
        "a removal is ignored",
        "Piecemeal/Step.lean",
        "!edges.contains edge",
        "!(edges.drop 1).contains edge",
    ),
    (
        "approval invents a grant",
        "Piecemeal/Step.lean",
        "(⟨paths, edges⟩, .approve",
        "(⟨paths, edges.map Prod.swap ++ edges⟩, .approve",
    ),
    (
        "approval keeps stale exposure",
        "Piecemeal/Step.lean",
        "(⟨paths, edges⟩, .approve",
        "(⟨fleet.paths, edges⟩, .approve",
    ),
    (
        "approval hides new exposure",
        "Piecemeal/Step.lean",
        "after.length - before.length",
        "after.length - before.length - 1",
    ),
    (
        "approval lists nodes twice",
        "Piecemeal/Step.lean",
        "added.reverse.map Trail.node",
        "(added ++ added).reverse.map Trail.node",
    ),
    (
        "witness runs through a sink",
        "Piecemeal/Step.lean",
        "if sinks.contains path.node then some path else oldest",
        "if sinks.contains path.node && oldest.isNone then some path else oldest",
    ),
    (
        "witness is reversed",
        "Piecemeal/Step.lean",
        ".reject path.reversedNodes.reverse",
        ".reject path.reversedNodes",
    ),
    (
        "history starts with a decision",
        "Piecemeal/History.lean",
        "(initialFleet sources, [])",
        "(initialFleet sources, [.approve []])",
    ),
    (
        "changes are decided backwards",
        "Piecemeal/History.lean",
        "changes.foldl (advance sinks) start",
        "changes.reverse.foldl (advance sinks) start",
    ),
    (
        "grow forgets the edges a newly exposed node enables",
        "Piecemeal/Grow.lean",
        "(queue (ready.erase place) (out edge.2))",
        "(ready.erase place)",
    ),
    (
        "grow extends the trail of an edge's target",
        "Piecemeal/Grow.lean",
        "let source := seen[edge.1]?.or (base edge.1)",
        "let source := seen[edge.2]?.or (base edge.2)",
    ),
    (
        "grow exposes a node again",
        "Piecemeal/Grow.lean",
        "if (seen[edge.2]?.or (base edge.2)).isSome then",
        "if (base edge.2).isSome then",
    ),
    (
        "grow takes the oldest edge first",
        "Piecemeal/Grow.lean",
        "match ready.maxKey? with",
        "match ready.minKey? with",
    ),
    (
        "new edges are placed backwards",
        "Piecemeal/Grow.lean",
        "edges.foldr (fun edge numbered ↦ ((numbered.2, edge) :: numbered.1, numbered.2 + 1)) ([], next)",
        "edges.foldl (fun numbered edge ↦ (numbered.1 ++ [(numbered.2, edge)], numbered.2 + 1)) ([], next)",
    ),
    (
        "edges are listed under their targets",
        "Piecemeal/Grow.lean",
        "leaving.insert edge.2.1 (edge :: leaving.getD edge.2.1 [])",
        "leaving.insert edge.2.2 (edge :: leaving.getD edge.2.2 [])",
    ),
    (
        "a removed edge stays listed",
        "Piecemeal/Grow.lean",
        "(fun placed ↦ !gone.contains placed.2)",
        "(fun placed ↦ !gone.contains placed.2 || true)",
    ),
    (
        "the fleet's own edges are not looked at",
        "Piecemeal/Fast.lean",
        "late.getD node [] ++ indexed.leaving.getD node []",
        "late.getD node []",
    ),
    (
        "new edges are not looked at from what they expose",
        "Piecemeal/Fast.lean",
        "late.getD node [] ++ indexed.leaving.getD node []",
        "(late.getD node []).drop 1 ++ indexed.leaving.getD node []",
    ),
    (
        "new edges from exposed nodes are not ready",
        "Piecemeal/Fast.lean",
        "indexed.trails.contains edge.2.1",
        "indexed.trails.contains edge.2.2",
    ),
    (
        "a new edge is taken twice",
        "Piecemeal/Fast.lean",
        "freshFast granted (seen.insert edge) rest",
        "freshFast granted seen rest",
    ),
    (
        "a removed grant is kept",
        "Piecemeal/Fast.lean",
        "Std.HashSet.ofList removed",
        "Std.HashSet.ofList (removed.drop 1)",
    ),
    (
        "a removed grant is kept in its index",
        "Piecemeal/Fast.lean",
        "(fun kept edge ↦ kept.erase edge) granted",
        "(fun kept edge ↦ kept.insert edge) granted",
    ),
    (
        "a grant is forgotten in its index",
        "Piecemeal/Fast.lean",
        "(fun kept edge ↦ kept.insert edge) granted",
        "(fun kept edge ↦ kept.erase edge) granted",
    ),
    (
        "a removal leaves the edges listed",
        "Piecemeal/Fast.lean",
        "leaving := forget indexed.leaving gone removed",
        "leaving := indexed.leaving",
    ),
    (
        "new trails are not looked up later",
        "Piecemeal/Fast.lean",
        "insertTrails indexed.trails new,",
        "indexed.trails,",
    ),
    (
        "new edges are not listed for later",
        "Piecemeal/Fast.lean",
        "enter indexed.leaving placed, next⟩",
        "indexed.leaving, next⟩",
    ),
    (
        "places are given again",
        "Piecemeal/Fast.lean",
        "enter indexed.leaving placed, next⟩",
        "enter indexed.leaving placed, indexed.next⟩",
    ),
    (
        "a rejected change is kept",
        "Piecemeal/Fast.lean",
        "| some path => (indexed, .reject path.reversedNodes.reverse)",
        "| some path => ({ indexed with next }, .reject path.reversedNodes.reverse)",
    ),
    (
        "newly exposed nodes are listed backwards",
        "Piecemeal/Fast.lean",
        "new.reverse.map Trail.node",
        "new.map Trail.node",
    ),
    (
        "a session forgets a change",
        "Piecemeal/Fast.lean",
        "followFast sinks (stepFast indexed sinks change).1 rest",
        "followFast sinks indexed rest",
    ),
    (
        "an edge is taken to be in force",
        "Piecemeal/Fast.lean",
        "edges.all indexed.granted.contains",
        "edges.any indexed.granted.contains",
    ),
];

const TESTED: [Mutant; 8] = [
    (
        "a session goes on after a line it cannot read",
        "Main.lean",
        "  | .error message => refuse message\n\ndef main",
        "  | .error _ => follow input output session\n\ndef main",
    ),
    (
        "a line that was cut short is answered",
        "Main.lean",
        "if next.endsWith \"\\n\" then some",
        "if !next.isEmpty then some",
    ),
    (
        "a session starts with any names",
        "Worker/Protocol.lean",
        "  unless (sources ++ sinks).all validName do throw \"invalid node name\"\n",
        "",
    ),
    (
        "a change may name anything",
        "Worker/Protocol.lean",
        "  unless (flat edges).all validName do throw \"invalid node name\"\n  unless renderChange",
        "  unless (flat edges).all (fun _ ↦ true) do throw \"\"\n  unless renderChange",
    ),
    (
        "a question may name anything",
        "Worker/Protocol.lean",
        "  unless (flat edges).all validName do throw \"invalid node name\"\n  unless line \"granted\"",
        "  unless line \"granted\"",
    ),
    (
        "a name may hold a comma",
        "Worker/Protocol.lean",
        "\"_-.:/\".toList.contains char",
        "\"_-.:/,\".toList.contains char",
    ),
    (
        "a session takes any edge in force for all of them",
        "Worker/Protocol.lean",
        "if indexed.holds edges then",
        "if edges.any indexed.granted.contains then",
    ),
    (
        "sources and sinks may overlap",
        "Worker/Protocol.lean",
        "  unless sinks.all (!sources.contains ·) do throw \"sources and sinks overlap\"\n",
        "",
    ),
];

fn mutate((name, file, original, mutation): &Mutant) -> TempDir {
    let copy = tempfile::tempdir().unwrap();
    let copied = Command::new("cp")
        .args([
            "-r",
            ".lake",
            "Piecemeal",
            "Piecemeal.lean",
            "Worker",
            "Main.lean",
        ])
        .args(["lakefile.toml", "lake-manifest.json", "lean-toolchain"])
        .arg(copy.path())
        .current_dir(top!("kernel"))
        .status();
    assert!(copied.unwrap().success());
    let file = copy.path().join(file);
    let text = fs::read_to_string(&file).unwrap();
    assert_eq!(text.matches(original).count(), 1, "{name}");
    fs::write(&file, text.replace(original, mutation)).unwrap();
    copy
}

fn lake_build(directory: &Path, target: &str) -> Output {
    Command::new("lake")
        .args(["build", target])
        .current_dir(directory)
        .output()
        .unwrap()
}

fn breaks_a_proof(mutant: &Mutant) -> bool {
    let copy = mutate(mutant);
    let built = lake_build(copy.path(), "Piecemeal");
    let output = String::from_utf8_lossy(&built.stdout);
    !built.status.success() && output.contains("error: Piecemeal/Proofs/")
}

fn fails_the_session_test(mutant: &Mutant) -> bool {
    let copy = mutate(mutant);
    let built = lake_build(copy.path(), "kernel");
    assert!(built.status.success(), "{} does not build", mutant.0);
    let kernel = copy.path().join(".lake/build/bin/kernel");
    std::panic::catch_unwind(|| session::check(&kernel)).is_err()
}

fn survivors(mutants: &[Mutant], is_caught: fn(&Mutant) -> bool) -> Vec<&'static str> {
    let queue = Mutex::new(mutants.iter());
    let survivors = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                loop {
                    let Some(mutant) = queue.lock().unwrap().next() else {
                        break;
                    };
                    if !is_caught(mutant) {
                        survivors.lock().unwrap().push(mutant.0);
                    }
                }
            });
        }
    });
    survivors.into_inner().unwrap()
}

#[test]
#[ignore = "builds the kernel 42 times"]
fn kernel_mutants_are_caught() {
    assert_eq!(survivors(&PROVED, breaks_a_proof), Vec::<&str>::new());
    assert_eq!(
        survivors(&TESTED, fails_the_session_test),
        Vec::<&str>::new()
    );
}
