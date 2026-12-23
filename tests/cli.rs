//! Drives the real binary through `neonshell -c`.

use std::fs;
use std::path::PathBuf;
use std::process::Command;

struct Sandbox(PathBuf);

impl Sandbox {
    /// The name has a space and brackets so every test also covers awkward paths.
    fn new(name: &str) -> Self {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("{name} [x]"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn run(&self, script: &str) -> (String, String, i32) {
        let output = Command::new(env!("CARGO_BIN_EXE_neonshell"))
            .args(["-c", script])
            .current_dir(&self.0)
            .output()
            .unwrap();
        let text = |bytes| String::from_utf8_lossy(bytes).replace("\r\n", "\n");
        (text(&output.stdout), text(&output.stderr), output.status.code().unwrap())
    }

    fn out(&self, script: &str) -> String {
        let (out, err, _) = self.run(script);
        assert_eq!(err, "", "unexpected stderr from {script:?}");
        out
    }
}

#[test]
fn connectors_follow_exit_status() {
    let sh = Sandbox::new("connectors");
    assert_eq!(sh.out("cmd /c 'exit 3' || echo $?"), "3\n");
    assert_eq!(sh.out("cmd /c 'exit 3' && echo no; echo yes"), "yes\n");
    assert_eq!(sh.run("exit 7; echo no"), (String::new(), String::new(), 7));
    assert_eq!(sh.run("no-such-program").2, 127);
}

#[test]
fn variables_and_quotes() {
    let sh = Sandbox::new("variables");
    assert_eq!(sh.out("export A='x  y'; echo $A \"[${a}]\" '$A'"), "x  y [x  y] $A\n");
    assert_eq!(sh.out("export A=child && cmd /c 'echo %A%'"), "child\n");
    assert_eq!(sh.out("echo a$NOPE $NOPE \"\" b"), "a  b\n");
}

#[test]
fn redirects() {
    let sh = Sandbox::new("redirects");
    assert_eq!(sh.out("echo one > f; echo two >> f; cat < f"), "one\ntwo\n");
    assert_eq!(sh.out("cmd /c 'echo e 1>&2' 2>&1 | findstr e").trim(), "e");
    sh.out("cmd /c 'echo o& echo e 1>&2' > both 2>&1");
    assert_eq!(fs::read_to_string(sh.0.join("both")).unwrap().lines().count(), 2);
    assert_eq!(sh.out("echo gone > /dev/null; echo gone > nul; ls"), "both\nf\n");
}

#[test]
fn pipes_mix_builtins_and_programs() {
    let sh = Sandbox::new("pipes");
    assert_eq!(sh.out("echo hello | findstr hell | cat").trim(), "hello");
    // Larger than any pipe buffer, with a reader that quits at once: must not hang.
    fs::write(sh.0.join("big"), "x".repeat(4 << 20)).unwrap();
    assert_eq!(sh.out("cat big | echo done"), "done\n");
    assert_eq!(sh.out("cat big | cat > copy; cat copy | cat | cat").len(), 4 << 20);
    // Builtins in a pipeline act like subshells.
    assert_eq!(sh.out("mkdir d; cd d | cat; ls"), "d\\\nbig\ncopy\n");
}

#[test]
fn globs() {
    let sh = Sandbox::new("globs");
    sh.out("mkdir sub; touch b.txt A.TXT c.md .d.txt 'sub/s p.txt'");
    assert_eq!(sh.out("echo *.txt"), "A.TXT b.txt\n");
    assert_eq!(sh.out("echo '*.txt' *.none"), "*.txt *.none\n");
    assert_eq!(sh.out("echo sub/*"), "sub\\s p.txt\n");
    assert_eq!(sh.out("cd sub && echo ../*.md"), "..\\c.md\n");
}

#[test]
fn directories() {
    let sh = Sandbox::new("directories");
    let sub = format!("{}\\a\\b", sh.0.display());
    assert_eq!(sh.out("mkdir a/b; cd a/b; pwd; cmd /c cd"), format!("{sub}\n{sub}\n"));
    assert_eq!(sh.out("cd a; cd ..; cd - ; echo $PWD | cat").lines().count(), 2);
    assert_ne!(sh.run("cd missing").2, 0);
    assert!(sh.out("mkdir '!MY BIG DIR'; cd !MY BIG DIR; pwd").ends_with("\\!MY BIG DIR\n"));
    assert_ne!(sh.run("cd two missing").2, 0);
}

#[test]
fn file_commands() {
    let sh = Sandbox::new("files");
    sh.out("mkdir a; echo hi > a/f; cp -r a b; mv b/f b/g");
    assert_eq!(sh.out("cat b/g; ls b"), "hi\ng\n");
    assert_ne!(sh.run("cp a c").2, 0);
    assert_ne!(sh.run("cp -r a a/inner").2, 0);
    assert_ne!(sh.run("rm a").2, 0);
    sh.out("rm -r a; rm -f a");
    assert_eq!(sh.out("ls"), "b\\\n");
}

#[test]
fn rm_protects_important_directories() {
    let sh = Sandbox::new("protect");
    // Point HOME inside the sandbox so a broken guard could only delete sandbox files.
    sh.out("mkdir home/x work");
    for target in [".", "..\\work", "../home", "../home/x/.."] {
        let script = format!("export USERPROFILE=\"$PWD/home/x\"; cd work; rm -rf {target}");
        let (_, err, status) = sh.run(&script);
        assert!(status != 0 && err.contains("refusing"), "{target}: {err}");
    }
    assert_eq!(sh.out("ls"), "home\\\nwork\\\n");
}

#[test]
fn rm_removes_a_link_but_not_its_target() {
    let sh = Sandbox::new("links");
    sh.out("mkdir real; touch real/keep; cmd /c 'mklink /J link real' > nul");
    sh.out("rm -r link/");
    assert_eq!(sh.out("ls; ls real"), "real\\\nkeep\n");
}

#[test]
fn scripts_and_aliases() {
    let sh = Sandbox::new("scripts");
    fs::write(sh.0.join("s"), "# comment\nalias hi='echo hello'\n\nhi |\n  cat\nX='\n").unwrap();
    fs::write(sh.0.join("loop"), "source loop\n").unwrap();
    let (out, err, status) = sh.run("source s");
    assert_eq!((out.as_str(), status), ("hello\n", 2));
    assert!(err.contains("unclosed"));
    assert!(sh.run("source loop").1.contains("nested too deeply"));
    assert_eq!(sh.run("source s > f").2, 2);
}

#[test]
fn batch_files_get_their_arguments() {
    let sh = Sandbox::new("batch");
    fs::write(sh.0.join("t.cmd"), "@echo %1\r\n").unwrap();
    assert_eq!(sh.out(".\\t 'a b & c'"), "\"a b & c\"\n");
    assert_eq!(sh.run("t").2, 127);
}
