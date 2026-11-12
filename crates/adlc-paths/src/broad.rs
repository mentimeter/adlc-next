//! Visible risks in shell commands whose write targets are unknown.

#[cfg(test)]
mod tests {
    use super::risk;

    #[test]
    fn visible_risks_are_found_even_inside_quotes() {
        for command in [
            "bash -c 'ln -s a b'",
            "command link a b",
            "bash -c 'mklink a b'",
            "bash -c 'cp -sl a b'",
            "bash -c 'cp --symbolic-link a b'",
            "bash -c 'cp --link a b'",
            "python3 -c \"os.symlink('a', 'b')\"",
            "node -e \"fs.symlinkSync('a', 'b')\"",
            "python3 gen.py ../x",
            r"python3 gen.py ..\x",
            r"python3 gen.py a\..\x",
            r"bash -c 'l\n -s a b'",
            "python3 gen.py /outside/x",
            "python3 gen.py /work/repo2/x",
            "python3 gen.py /tmp/x",
            "python3 gen.py /dev/null/x",
            "python3 gen.py C:/outside/x",
            r"python3 gen.py C:\outside\x",
            "python3 gen.py ~/x",
            "python3 gen.py ~user/x",
            "python3 gen.py $HOME/x",
            "python3 gen.py --out=${OUT}/x",
            "python3 gen.py --out=$_OUT/x",
        ] {
            assert!(risk(command, None, "/work/repo").is_some(), "{command}");
        }
    }

    #[test]
    fn plain_paths_and_shell_values_are_not_risks() {
        for command in [
            "python3 -c 1",
            "npm test",
            "cargo build",
            "python3 gen.py /work/repo/src/out.rs",
            "python3 gen.py /work/repo",
            "npm test > /dev/null 2>&1",
            "python3 x.py > /dev/stdout 2> /dev/stderr",
            "git diff HEAD..main | python3 fmt.py",
            "awk '{print $1}' a.txt | python3 x.py",
            "python3 -c \"print('a/b')\"",
            "python3 x.py $?",
            "python3 x.py a..b",
        ] {
            assert_eq!(risk(command, None, "/work/repo"), None, "{command}");
        }
    }

    #[test]
    fn workdirs_are_resolved_inside_the_worktree() {
        for workdir in ["/outside", "/work/repo2", "../outside", "~/work", "$HOME", "${OUT}/x"] {
            assert!(risk("python3 -c 1", Some(workdir), "/work/repo").is_some(), "{workdir}");
        }
        for workdir in ["", ".", "src", "/work/repo", "/work/repo/src"] {
            assert_eq!(risk("python3 -c 1", Some(workdir), "/work/repo"), None, "{workdir}");
        }
    }
}
