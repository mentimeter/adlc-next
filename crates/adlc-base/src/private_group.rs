//! Find out whether a Linux group is the current user's private group: only that user, or root, can be in it.
//!
//! Homebrew on Linux makes its folders writable by the user's primary group. Most distributions give each user a
//! private primary group, so that write access is owner-only in practice. Every rule here fails closed.
use std::path::Path;

/// Folders of systemd user and group records. A record there can add a member to any group.
const USERDB_DIRS: [&str; 5] = [
    "etc/userdb",
    "run/userdb",
    "run/host/userdb",
    "usr/local/lib/userdb",
    "usr/lib/userdb",
];

/// systemd user record services that add no members to existing groups. `io.systemd.Home` can, so it refuses.
const VARLINK_SERVICES: [&str; 4] = [
    "io.systemd.DynamicUser",
    "io.systemd.Machine",
    "io.systemd.Multiplexer",
    "io.systemd.NameServiceSwitch",
];

/// True when `gid` is the private group of `user`, read from the account files under `root`.
pub(crate) fn private(root: &Path, gid: u32, user: u32) -> bool {
    let read = |path: &str| std::fs::read_to_string(root.join(path)).ok();
    let (Some(nsswitch), Some(passwd), Some(group)) = (
        read("etc/nsswitch.conf"),
        read("etc/passwd"),
        read("etc/group"),
    ) else {
        return false;
    };
    let mut systemd = false;
    for (database, required) in [("passwd", true), ("group", true), ("initgroups", false)] {
        match sources(&nsswitch, database) {
            Ok(Some(list))
                if !list.is_empty() && list.iter().all(|s| matches!(*s, "files" | "systemd")) =>
            {
                systemd |= list.contains(&"systemd");
            }
            Ok(None) if !required => {}
            _ => return false,
        }
    }
    (!systemd || systemd_adds_no_members(root)) && only_user_in(gid, user, &passwd, &group)
}

/// The sources of one database in `nsswitch.conf`, without `[STATUS=action]` items. An action can only stop a
/// lookup early or merge results, so every listed source still counts. `Err` means the file cannot be trusted.
fn sources<'a>(conf: &'a str, database: &str) -> Result<Option<Vec<&'a str>>, ()> {
    let mut found = None;
    for line in conf.lines() {
        let line = line.split('#').next().unwrap_or_default();
        let Some((key, mut rest)) = line.split_once(':') else {
            if line.trim().is_empty() {
                continue;
            }
            return Err(());
        };
        if !key.trim().eq_ignore_ascii_case(database) {
            continue;
        }
        if found.is_some() {
            return Err(());
        }
        let mut list = Vec::new();
        while let Some(open) = rest.find('[') {
            let (before, after) = rest.split_at(open);
            let close = after.find(']').ok_or(())?;
            if before.contains(']') || after[1..close].contains('[') {
                return Err(());
            }
            list.extend(before.split_whitespace());
            rest = &after[close + 1..];
        }
        if rest.contains(']') {
            return Err(());
        }
        list.extend(rest.split_whitespace());
        found = Some(list);
    }
    Ok(found)
}

fn empty_or_missing(folder: &Path) -> bool {
    match std::fs::read_dir(folder) {
        Ok(mut entries) => entries.next().is_none(),
        Err(error) => error.kind() == std::io::ErrorKind::NotFound,
    }
}

fn systemd_adds_no_members(root: &Path) -> bool {
    if !USERDB_DIRS
        .iter()
        .all(|folder| empty_or_missing(&root.join(folder)))
    {
        return false;
    }
    match std::fs::read_dir(root.join("run/systemd/userdb")) {
        Ok(mut entries) => entries.all(|entry| {
            entry.is_ok_and(|entry| {
                entry
                    .file_name()
                    .to_str()
                    .is_some_and(|name| VARLINK_SERVICES.contains(&name))
            })
        }),
        Err(error) => error.kind() == std::io::ErrorKind::NotFound,
    }
}

/// Lines of an account file split into fields. `None` when a line does not have `fields` fields.
fn records(text: &str, fields: usize) -> Option<Vec<Vec<&str>>> {
    text.lines()
        .filter(|line| !line.trim().is_empty() && !line.starts_with('#'))
        .map(|line| {
            let parts: Vec<_> = line.split(':').collect();
            // `+` and `-` lines pull in NIS accounts.
            (parts.len() == fields && !parts[0].starts_with(['+', '-'])).then_some(parts)
        })
        .collect()
}

/// The group has the user's name, is the user's primary group, and has no other member than the user or root.
fn only_user_in(gid: u32, user: u32, passwd: &str, group: &str) -> bool {
    let (Some(passwd), Some(group)) = (records(passwd, 7), records(group, 4)) else {
        return false;
    };
    let mut allowed = Vec::new();
    let mut account = None;
    for entry in &passwd {
        let (Ok(user_number), Ok(primary)) = (entry[2].parse::<u32>(), entry[3].parse::<u32>())
        else {
            return false;
        };
        if user_number == user || user_number == 0 {
            allowed.push(entry[0]);
            if user_number == user && account.is_none() {
                account = Some((entry[0], primary));
            }
        } else if primary == gid {
            return false;
        }
    }
    let Some((name, _)) = account.filter(|(_, primary)| *primary == gid) else {
        return false;
    };
    let mut named = false;
    for entry in &group {
        let Ok(id) = entry[2].parse::<u32>() else {
            return false;
        };
        if id != gid {
            continue;
        }
        named |= entry[0] == name;
        if !entry[3]
            .split(',')
            .map(str::trim)
            .filter(|member| !member.is_empty())
            .all(|member| allowed.contains(&member))
        {
            return false;
        }
    }
    named
}

#[cfg(test)]
mod tests {
    use super::*;
    use adlc_conformance::fixture::Scratch;

    const NSSWITCH: &str = "passwd: files systemd\ngroup: files [SUCCESS=merge] systemd\n";
    const PASSWD: &str = "root:x:0:0:root:/root:/bin/sh\nalex:x:1000:1000::/home/alex:/bin/sh\nsam:x:1001:1001::/home/sam:/bin/sh\n";
    const GROUP: &str = "root:x:0:\nalex:x:1000:\nsam:x:1001:\nadm:x:4:alex,sam\n";

    struct Root(Scratch);

    impl Root {
        fn new(nsswitch: &str, passwd: &str, group: &str) -> Self {
            let root = Scratch::temp("adlc-private-group");
            std::fs::create_dir_all(root.join("etc")).unwrap();
            std::fs::write(root.join("etc/nsswitch.conf"), nsswitch).unwrap();
            std::fs::write(root.join("etc/passwd"), passwd).unwrap();
            std::fs::write(root.join("etc/group"), group).unwrap();
            Self(root)
        }
    }

    fn private_with(nsswitch: &str, passwd: &str, group: &str, gid: u32) -> bool {
        private(&Root::new(nsswitch, passwd, group).0, gid, 1000)
    }

    #[test]
    fn only_the_users_own_group_is_private() {
        let files = "passwd: files\ngroup: files\n";
        let guest = format!("{PASSWD}guest:x:1002:1000::/home/guest:/bin/sh\n");
        let rows: [(&str, &str, String, String, u32, bool); 12] = [
            (
                "own group",
                NSSWITCH,
                PASSWD.into(),
                GROUP.into(),
                1000,
                true,
            ),
            (
                "own and root members",
                files,
                PASSWD.into(),
                GROUP.replace("alex:x:1000:", "alex:x:1000:alex,root"),
                1000,
                true,
            ),
            (
                "another member",
                NSSWITCH,
                PASSWD.into(),
                GROUP.replace("alex:x:1000:", "alex:x:1000:sam"),
                1000,
                false,
            ),
            (
                "another name for the id",
                NSSWITCH,
                PASSWD.into(),
                format!("{GROUP}shared:x:1000:sam\n"),
                1000,
                false,
            ),
            (
                "another account's primary group",
                NSSWITCH,
                guest,
                GROUP.into(),
                1000,
                false,
            ),
            (
                "shared group",
                NSSWITCH,
                PASSWD.into(),
                GROUP.into(),
                4,
                false,
            ),
            (
                "another user's group",
                NSSWITCH,
                PASSWD.into(),
                GROUP.into(),
                1001,
                false,
            ),
            (
                "root's group",
                NSSWITCH,
                PASSWD.into(),
                GROUP.into(),
                0,
                false,
            ),
            (
                "primary group with another name",
                NSSWITCH,
                PASSWD.replace(":1000:1000:", ":1000:4:"),
                "adm:x:4:\n".into(),
                4,
                false,
            ),
            (
                "NIS passwd entry",
                NSSWITCH,
                format!("{PASSWD}+::::::\n"),
                GROUP.into(),
                1000,
                false,
            ),
            (
                "NIS group entry",
                NSSWITCH,
                PASSWD.into(),
                format!("{GROUP}+:::\n"),
                1000,
                false,
            ),
            (
                "unreadable passwd line",
                NSSWITCH,
                "alex:x:1000\n".into(),
                GROUP.into(),
                1000,
                false,
            ),
        ];
        for (name, nsswitch, passwd, group, gid, expected) in rows {
            assert_eq!(
                private_with(nsswitch, &passwd, &group, gid),
                expected,
                "{name}"
            );
        }
        let root = Root::new(NSSWITCH, PASSWD, GROUP);
        std::fs::remove_file(root.0.join("etc/nsswitch.conf")).unwrap();
        assert!(!private(&root.0, 1000, 1000), "missing nsswitch.conf");
    }

    #[test]
    fn refuses_other_account_sources() {
        for nsswitch in [
            "passwd: files sss\ngroup: files sss\n",
            "passwd: files\ngroup: files ldap\n",
            "passwd: compat\ngroup: compat\n",
            "passwd: files\ngroup: files\ninitgroups: files winbind\n",
            "passwd: files\n",
            "passwd: files\ngroup:\n",
            "passwd: files\ngroup: files\ngroup: files ldap\n",
            "passwd: files\nGROUP: ldap\ngroup: files\n",
            "passwd: files\ngroup: files [NOTFOUND=return ldap\n",
            "passwd: files\ngroup: files ] ldap\n",
            "passwd: files\ngroup: files\nnot a database line\n",
        ] {
            assert!(!private_with(nsswitch, PASSWD, GROUP, 1000), "{nsswitch}");
        }
    }

    #[test]
    fn systemd_records_that_can_add_members_refuse() {
        let root = Root::new(NSSWITCH, PASSWD, GROUP);
        let services = root.0.join("run/systemd/userdb");
        std::fs::create_dir_all(&services).unwrap();
        for service in VARLINK_SERVICES {
            std::fs::write(services.join(service), "").unwrap();
        }
        std::fs::create_dir_all(root.0.join("etc/userdb")).unwrap();
        assert!(private(&root.0, 1000, 1000));

        std::fs::write(services.join("io.systemd.Home"), "").unwrap();
        assert!(!private(&root.0, 1000, 1000));
        std::fs::remove_file(services.join("io.systemd.Home")).unwrap();

        std::fs::write(root.0.join("etc/userdb/sam:alex.membership"), "").unwrap();
        assert!(!private(&root.0, 1000, 1000));

        // Without the systemd source, nothing reads those records.
        std::fs::write(
            root.0.join("etc/nsswitch.conf"),
            "passwd: files\ngroup: files\n",
        )
        .unwrap();
        assert!(private(&root.0, 1000, 1000));
    }
}
