use super::{neighbor_test, new_test_name};

fn is_test(path: &str) -> bool {
    path.contains(".test.") || path.starts_with("tests/") || path.contains("/test_")
}

#[test]
fn suggested_name_follows_the_nearest_neighbor() {
    let tracked = [
        "src/price.ts",
        "lib/price.test.ts",
        "src/price.test.ts",
        "src/pricer.test.ts",
        "src/other.test.ts",
    ];
    let neighbor = neighbor_test("src/price.ts", tracked.into_iter(), is_test).unwrap();
    assert_eq!(neighbor, "src/price.test.ts");
    assert_eq!(
        new_test_name(neighbor, |path| !tracked.contains(&path)).unwrap(),
        "src/price_mutation.test.ts"
    );
}

#[test]
fn suggested_name_keeps_the_neighbor_style_and_skips_taken_names() {
    for (source, tracked, expected) in [
        (
            "src/price-list.ts",
            &[
                "src/__tests__/price-list.test.ts",
                "src/price-list-mutation.test.ts",
            ][..],
            "src/__tests__/price-list-mutation.test.ts",
        ),
        (
            "src/price.rs",
            &["tests/price.rs"][..],
            "tests/price_mutation.rs",
        ),
        (
            "app/price.py",
            &["app/test_price.py", "app/test_price_mutation.py"][..],
            "app/test_price_mutation2.py",
        ),
    ] {
        let neighbor = neighbor_test(source, tracked.iter().copied(), is_test).unwrap();
        let name = new_test_name(neighbor, |path| !tracked.contains(&path)).unwrap();
        assert_eq!(name, expected, "{source}");
    }
}

#[test]
fn no_neighbor_gives_no_suggestion() {
    let tracked = ["src/other.test.ts", "src/price.ts"];
    assert!(neighbor_test("src/price.ts", tracked.into_iter(), is_test).is_none());
    assert!(neighbor_test(".hidden", tracked.into_iter(), is_test).is_none());
}
