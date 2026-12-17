//! Public process and shell contracts. Run with `cargo test -p loimi --test completion`.
use std::fs;
use std::path::Path;
use std::process::Command;

const LOIMI: &str = env!("CARGO_BIN_EXE_loimi");
const SHELLS: [&str; 6] = ["bash", "zsh", "fish", "powershell", "elvish", "nushell"];

fn isolated(program: &str, dir: &Path) -> Command {
    let mut cmd = Command::new(program);
    let binary_dir = Path::new(LOIMI).parent().unwrap().to_owned();
    let path = std::env::var_os("PATH").unwrap();
    let paths = std::iter::once(binary_dir).chain(std::env::split_paths(&path));
    cmd.current_dir(dir)
        .env_clear()
        .env("PATH", std::env::join_paths(paths).unwrap())
        .env("POWERSHELL_TELEMETRY_OPTOUT", "1")
        .env("POWERSHELL_UPDATECHECK", "Off")
        .env("SHELL", "/bin/sh")
        .env("TERM", "dumb")
        .env("XDG_RUNTIME_DIR", dir)
        .env("HOME", dir)
        .env("XDG_CONFIG_HOME", dir.join("config"))
        .env("XDG_DATA_HOME", dir.join("data"));
    cmd
}

fn generate(dir: &Path, shell: &str) -> String {
    let output = isolated(LOIMI, dir)
        .args(["completion", shell])
        .output()
        .unwrap();
    assert!(output.status.success(), "{shell}: {output:?}");
    assert!(output.stderr.is_empty(), "{shell}: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn scripts_go_to_stdout_regardless_of_configuration_and_output_mode() {
    for shell in SHELLS {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path();
        let script = generate(dir, shell);
        assert!(fs::read_dir(dir).unwrap().next().is_none(), "{shell}");
        for token in ["loimi", "subscription", "refresh", "network", "udp", "json"] {
            assert!(script.contains(token), "{shell} omitted {token}");
        }

        let config = dir.join("broken.kdl");
        fs::write(&config, "{invalid").unwrap();
        let output = isolated(LOIMI, dir)
            .env("LOIMI_CONFIG", &config)
            .args(["--output", "json", "completion", shell])
            .output()
            .unwrap();
        assert!(output.status.success(), "{shell}: {output:?}");
        assert!(output.stderr.is_empty(), "{shell}: {output:?}");
        assert!(output.stdout == script.as_bytes(), "{shell} changed script");
        assert_eq!(fs::read_to_string(config).unwrap(), "{invalid");
        assert_eq!(fs::read_dir(dir).unwrap().count(), 1, "{shell}");
    }
}

#[test]
fn invalid_shell_is_a_usage_error_without_side_effects() {
    let home = tempfile::tempdir().unwrap();
    let output = isolated(LOIMI, home.path())
        .args(["completion", "unsupported", "--install"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty());
    assert!(!output.stderr.is_empty());
    assert!(fs::read_dir(home.path()).unwrap().next().is_none());
}

// Always exercise installation. Skip only the interactive probe when its shell
// is unavailable. A broken script or interpreter must fail the test.
fn exercise(shell: &str, program: &str, complete: impl Fn(&Path, &str) -> String) {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path();
    let output = isolated(LOIMI, dir)
        .args(["completion", shell, "--install"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{shell}: {output:?}");
    assert!(output.stderr.is_empty(), "{shell}: {output:?}");
    let installed = match shell {
        "bash" => "data/bash-completion/completions/loimi",
        "zsh" => "data/zsh/site-functions/_loimi",
        "fish" => "config/fish/completions/loimi.fish",
        "powershell" => "data/loimi/completions/loimi.ps1",
        "elvish" => "config/elvish/lib/loimi.elv",
        "nushell" => "config/nushell/autoload/loimi.nu",
        _ => unreachable!(),
    };
    let script = fs::read_to_string(dir.join(installed)).unwrap();
    assert!(
        script == generate(dir, shell),
        "{shell} installed the wrong script"
    );
    if let Err(e) = isolated(program, dir).arg("--version").output() {
        assert_eq!(e.kind(), std::io::ErrorKind::NotFound, "{program}: {e}");
        eprintln!("{program} unavailable; skipping live completion checks");
        return;
    }

    fs::write(dir.join("sample.kdl"), "").unwrap();
    for (line, expected) in [
        ("loimi proxy subscription re", "refresh"),
        ("loimi proxy subscription put --exp", "--expected-revision"),
        ("loimi proxy check example --network u", "udp"),
        ("loimi --output j", "json"),
        ("loimi interface plan wan0 admin-d", "admin-down"),
        ("loimi quota show out", "outlet"),
        ("loimi maintenance complete 1 s", "success"),
        ("loimi --config samp", "sample.kdl"),
    ] {
        let result = complete(dir, line);
        assert!(
            result.lines().any(|s| {
                // Fish appends a tab and description; Zsh may insert a trailing
                // equals sign. PowerShell can qualify relative filenames.
                let token = s.split_once('\t').map_or(s, |(word, _)| word).trim();
                token == expected
                    || token.strip_suffix('=') == Some(expected)
                    || token.strip_prefix("./") == Some(expected)
            }),
            "{shell}: {line:?} should offer {expected:?}, got {result:?}"
        );
    }
}

fn run(dir: &Path, line: &str, program: &str, args: &[&str]) -> String {
    let output = isolated(program, dir)
        .env("LINE", line)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{program} {line:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn bash() {
    // Ask Bash which function the script actually registered.
    let probe = r#"
source "$XDG_DATA_HOME/bash-completion/completions/loimi" || exit 1
spec=$(complete -p loimi) || exit 1
fn=${spec#* -F }
COMP_LINE=$LINE
COMP_POINT=${#LINE}
read -ra COMP_WORDS <<< "$LINE"
COMP_CWORD=$((${#COMP_WORDS[@]} - 1))
"${fn%% *}" loimi "${COMP_WORDS[-1]}" "${COMP_WORDS[-2]}"
printf '%s\n' "${COMPREPLY[@]}"
"#;
    exercise("bash", "bash", |dir, line| {
        run(dir, line, "bash", &["--noprofile", "--norc", "-c", probe])
    });
}

#[test]
fn fish() {
    exercise("fish", "fish", |dir, line| {
        run(dir, line, "fish", &["-c", r#"complete -C "$LINE""#])
    });
}

#[test]
fn powershell() {
    let probe = r#"
. ./data/loimi/completions/loimi.ps1
(TabExpansion2 $env:LINE $env:LINE.Length).CompletionMatches.CompletionText
"#;
    exercise("powershell", "pwsh", |dir, line| {
        run(
            dir,
            line,
            "pwsh",
            &[
                "-NoProfile",
                "-NoLogo",
                "-NonInteractive",
                "-Command",
                probe,
            ],
        )
    });
}

#[test]
fn nushell() {
    exercise("nushell", "nu", |dir, line| {
        let source = format!("use config/nushell/autoload/loimi.nu *\n{line}");
        fs::write(dir.join("query.nu"), &source).unwrap();
        let json = run(
            dir,
            line,
            "nu",
            &[
                "-n",
                "--ide-complete",
                &source.len().to_string(),
                "query.nu",
            ],
        );
        #[derive(serde::Deserialize)]
        struct Response {
            completions: Vec<String>,
        }
        let response: Response = serde_json::from_str(&json).unwrap();
        // Nu returns full subcommands but only the current option or value.
        response
            .completions
            .iter()
            .filter_map(|s| s.split_whitespace().next_back())
            .collect::<Vec<_>>()
            .join("\n")
    });
}

// ZLE and Elvish only expose their completion APIs inside a terminal. Use
// util-linux script with a deadline in case a broken startup script hangs.
fn terminal(dir: &Path, line: &str, command: &str) -> String {
    run(
        dir,
        line,
        "timeout",
        &["10s", "script", "-qec", command, "/dev/null"],
    )
}

#[test]
fn zsh() {
    let rc = r#"
fpath=("$XDG_DATA_HOME/zsh/site-functions" $fpath)
autoload -Uz compinit && compinit -D -i || exit 1
function zle-line-init {
    BUFFER=$LINE; CURSOR=$#BUFFER
    zle expand-or-complete
    print -r -- "${${(z)BUFFER}[-1]}" > result
    BUFFER=exit; zle accept-line
}
zle -N zle-line-init
"#;
    exercise("zsh", "zsh", |dir, line| {
        fs::write(dir.join(".zshrc"), rc).unwrap();
        terminal(dir, line, "zsh -di");
        fs::read_to_string(dir.join("result")).unwrap()
    });
}

#[test]
fn elvish() {
    let rc = r#"
use loimi
use str
for item [($edit:completion:arg-completer[loimi] (str:split ' ' $E:LINE))] {
    if (eq (kind-of $item) map) { echo $item[stem] } else { echo $item }
}
exit
"#;
    exercise("elvish", "elvish", |dir, line| {
        fs::write(dir.join("probe.elv"), rc).unwrap();
        terminal(dir, line, "elvish -rc ./probe.elv -db /dev/null")
    });
}
