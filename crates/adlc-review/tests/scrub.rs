mod support;
use adlc_review::packet::Packet;
use support::{Repo, RUN};
#[test]
fn scrubbed_packet_is_repeatable_and_token_free() {
    let repo = Repo::default();
    let token = ["gh", "p_", &"a".repeat(36)].concat();
    let bearer = ["synthetic", "bearer", "value"].join("-");
    repo.write("src/a.rs", &format!("{token}\nAuthorization: Bearer {bearer}\npassword = '{token}'\n"));
    let first = Packet::build(&repo.top, &repo.base, &repo.base, RUN, 1).unwrap().render().unwrap();
    let second = Packet::build(&repo.top, &repo.base, &repo.base, RUN, 1).unwrap().render().unwrap();
    assert_eq!(first, second);
    assert!(!first.contains(&token)); assert!(!first.contains(&bearer));
    assert!(first.contains("<redacted:"));
}
