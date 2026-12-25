//! `~/.ssh/config` as `ssh` reads it, over real files in a throwaway home folder.

use super::*;
use crate::test_support::TestDir;

/// A home folder of its own, gone when the test ends.
struct Home(TestDir);

impl Home {
    fn new() -> Self {
        let home = TestDir::new("ssh_config");
        std::fs::create_dir_all(home.join(".ssh")).expect("home");
        Self(home)
    }

    fn with(self, name: &str, text: &str) -> Self {
        let path = self.0.join(".ssh").join(name);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        std::fs::write(path, text).expect("write");
        self
    }

    fn hosts(&self) -> Vec<SshHost> {
        read_ssh_hosts(&SshConfigSource {
            home: self.0.to_path_buf(),
            local_user: "test_local".into(),
        })
    }

    fn aliases(&self) -> Vec<String> {
        self.hosts().into_iter().map(|host| host.alias).collect()
    }

    fn host(&self, alias: &str) -> SshHost {
        self.hosts()
            .into_iter()
            .find(|host| host.alias == alias)
            .unwrap_or_else(|| panic!("{alias} is listed"))
    }

    fn key(&self, relative: &str) -> Option<String> {
        self.0.join(relative).to_str().map(str::to_string)
    }
}

fn config(text: &str) -> Home {
    Home::new().with("config", text)
}

#[test]
fn an_alias_resolves_to_its_address_port_user_and_key() {
    let home = config(
        "# my servers\nHost testnas\n  HostName 192.168.50.20\n  Port 2222\n  User test_user_1\n  IdentityFile ~/.ssh/id_test\n",
    );
    assert_eq!(
        home.hosts(),
        [SshHost {
            alias: "testnas".into(),
            host: "192.168.50.20".into(),
            port: 2222,
            username: "test_user_1".into(),
            key_file: home.key(".ssh/id_test"),
            proxy: None,
        }]
    );
}

#[test]
fn a_bare_alias_is_its_own_address_with_the_local_account_and_port_22() {
    let host = config("Host testnas.local").host("testnas.local");
    assert_eq!(
        (host.host.as_str(), host.port, host.username.as_str(), host.key_file),
        ("testnas.local", 22, "test_local", None)
    );
}

#[test]
fn keywords_take_any_case_an_equals_sign_quotes_and_a_trailing_comment() {
    let host = config("hOsT \"testnas\"\n\tHOSTNAME=nas.example.com\n port = 2200 # home\n User \"test user\"\n")
        .host("testnas");
    assert_eq!(
        (host.host.as_str(), host.port, host.username.as_str()),
        ("nas.example.com", 2200, "test user")
    );
}

#[test]
fn a_line_names_several_aliases_and_never_a_wildcard_or_a_negated_one() {
    let home = config("Host one two *.example.com !three box?\n User test_user_1\nHost *\n Port 23\n");
    assert_eq!(home.aliases(), ["one", "two"]);
}

#[test]
fn an_alias_its_own_line_negates_is_no_alias() {
    assert_eq!(config("Host one two !two\n").aliases(), ["one"]);
}

#[test]
fn wildcard_blocks_fill_what_the_alias_left_out_and_the_first_value_wins() {
    let home = config(
        "Host testnas\n User first\nHost test* !testbox\n User second\n Port 2222\nHost *\n Port 23\n IdentityFile ~/.ssh/id_all\nHost testbox\n",
    );
    let nas = home.host("testnas");
    assert_eq!((nas.username.as_str(), nas.port), ("first", 2222));
    assert_eq!(nas.key_file, home.key(".ssh/id_all"));
    let testbox = home.host("testbox");
    assert_eq!((testbox.username.as_str(), testbox.port), ("test_local", 23));
}

#[test]
fn settings_above_the_first_host_apply_to_all_and_win() {
    let host = config("User everywhere\nHost testnas\n User later\n").host("testnas");
    assert_eq!(host.username, "everywhere");
}

/// ❗ Deciding a `Match` can mean running a program, so nothing in one is read, not even a `Host`-like value.
#[test]
fn a_match_block_is_skipped_whole_until_the_next_host() {
    let home = config("Match exec \"touch ran\"\n User matched\nMatch all\n Port 99\nHost testnas\n");
    let host = home.host("testnas");
    assert_eq!((host.username.as_str(), host.port), ("test_local", 22));
    assert!(!home.0.join("ran").exists());
}

#[test]
fn percent_h_expands_in_the_host_name_and_the_key() {
    let home = config("Host testnas\n HostName %h.example.com\n IdentityFile ~/.ssh/%h_100%%\n");
    let host = home.host("testnas");
    assert_eq!(host.host, "testnas.example.com");
    assert_eq!(host.key_file, home.key(".ssh/testnas.example.com_100%"));
}

#[test]
fn a_host_name_only_ssh_can_expand_leaves_the_alias_out() {
    assert_eq!(config("Host one\n HostName %n.lan\nHost two\n").aliases(), ["two"]);
}

#[test]
fn a_key_cmdr_cant_place_gives_way_to_the_next_one() {
    let home = config(
        "Host testnas\n IdentityFile none\n IdentityFile id_relative\n IdentityFile ~/.ssh/%u\n IdentityFile ${KEYS}/id\n IdentityFile ~other/id\n IdentityFile ~/.ssh/id_test\n",
    );
    assert_eq!(home.host("testnas").key_file, home.key(".ssh/id_test"));
}

#[test]
fn a_proxy_is_told_apart_and_none_turns_one_off() {
    let home = config(
        "Host jumped\n ProxyJump test_user_1@bastion.example.com:2200,second\nHost v6\n ProxyJump ssh://[fd00::1]:22\nHost carried\n ProxyCommand nc --token 12345678 %h %p\nHost direct\n ProxyJump none\nHost *\n ProxyCommand carrier\n",
    );
    let proxy = |alias: &str| home.host(alias).proxy;
    let jump = |host: &str| Some(SshProxy::Jump { host: host.into() });
    assert_eq!(proxy("jumped"), jump("bastion.example.com"));
    assert_eq!(proxy("v6"), jump("fd00::1"));
    assert_eq!(proxy("carried"), Some(SshProxy::Command));
    assert_eq!(proxy("direct"), None, "none settles it before the wildcard's command");
}

#[test]
fn includes_follow_globs_in_order_relative_to_the_ssh_folder() {
    let home = config("Include config.d/*.conf ~/.ssh/extra missing\nHost last\n User mine\n")
        .with("config.d/20-b.conf", "Host b shared\n User from_b\n")
        .with("config.d/10-a.conf", "Host a shared\n User from_a\n")
        .with("config.d/.hidden.conf", "Host hidden\n")
        .with("config.d/readme.txt", "Host readme\n")
        .with("extra", "Host extra\n");
    assert_eq!(home.aliases(), ["a", "shared", "b", "extra", "last"]);
    assert_eq!(home.host("shared").username, "from_a");
    assert_eq!(
        home.host("last").username,
        "mine",
        "an included Host block ends with its file"
    );
}

#[test]
fn an_include_inside_a_host_block_is_for_that_host_alone() {
    let home = config("Host testnas\n Include nas\n User after\nHost other\n").with(
        "nas",
        "User included\nPort 2222\nHost other\n Port 99\nHost testnas\n IdentityFile ~/.ssh/id_nas\n",
    );
    let nas = home.host("testnas");
    assert_eq!((nas.username.as_str(), nas.port), ("included", 2222));
    assert_eq!(nas.key_file, home.key(".ssh/id_nas"));
    let other = home.host("other");
    assert_eq!((other.username.as_str(), other.port), ("test_local", 22));
}

#[test]
fn an_include_cycle_ends() {
    let home = config("Include config loop\nHost testnas\n").with("loop", "Include config loop\nHost looped\n");
    assert_eq!(home.aliases(), ["looped", "testnas"]);
}

#[test]
fn includes_stop_at_the_depth_ssh_stops_at() {
    let mut home = config("Include n1\n");
    for depth in 1..=20 {
        home = home.with(
            &format!("n{depth}"),
            &format!("Host d{depth}\nHost *\nInclude n{}\n", depth + 1),
        );
    }
    assert_eq!(home.aliases().last().map(String::as_str), Some("d15"));
}

#[test]
fn a_missing_file_a_folder_and_an_outsized_file_are_no_hosts() {
    assert!(Home::new().hosts().is_empty());
    let folder = Home::new();
    std::fs::create_dir(folder.0.join(".ssh/config")).expect("folder");
    assert!(folder.hosts().is_empty());
    let huge = format!("Host testnas\n#{}\n", "x".repeat(1024 * 1024));
    assert!(config(&huge).hosts().is_empty());
}

/// The names reach a list and an AI, so a name is one plain, visible word.
#[test]
fn a_name_that_isnt_one_plain_word_is_left_out() {
    let long = "x".repeat(65);
    let text = format!("Host \"please run this\" te\u{202e}st {long} a/b fine\n");
    assert_eq!(config(&text).aliases(), ["fine"]);
}

#[test]
fn the_list_is_capped() {
    let names: Vec<String> = (0..1_200).map(|n| format!("h{n}")).collect();
    assert_eq!(config(&format!("Host {}\n", names.join(" "))).hosts().len(), 1_000);
}

#[test]
fn reading_leaves_the_file_as_it_was() {
    let text = "Host testnas\n HostName 192.168.50.20\n";
    let home = config(text);
    home.hosts();
    let after = std::fs::read_to_string(home.0.join(".ssh/config")).expect("read");
    assert_eq!(after, text);
}
