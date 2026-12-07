use crate::support;
fn leb(mut n: usize) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let b = (n & 127) as u8;
        n >>= 7;
        out.push(b | if n > 0 { 128 } else { 0 });
        if n == 0 {
            return out;
        }
    }
}
fn text(s: &str) -> Vec<u8> {
    [leb(s.len()), s.as_bytes().to_vec()].concat()
}
fn module(namespace: &str, name: &str) -> Vec<u8> {
    let mut out = b"\0asm\x01\0\0\0".to_vec();
    let dylink = [text("dylink.0"), vec![1, 4, 0, 0, 0, 0]].concat();
    out.extend([vec![0], leb(dylink.len()), dylink].concat());
    out.extend([1, 4, 1, 0x60, 0, 0]);
    let imports = [vec![1], text(namespace), text(name), vec![0, 0]].concat();
    out.extend([vec![2], leb(imports.len()), imports].concat());
    out
}
#[test]
fn wasi_is_refused_for_its_import_not_a_missing_language() {
    let error =
        adlc_mutator::wasm::inspect(&module("wasi_snapshot_preview1", "fd_write")).unwrap_err();
    assert!(error.message.contains("fd_write"), "{error}");
    let control = adlc_mutator::wasm::inspect(&module("env", "abort")).unwrap_err();
    assert!(!control.message.contains("invalid import"), "{control}");
    assert!(control.message.contains("export"), "{control}");
}
#[test]
fn every_shipped_module_passes_import_checks_and_loads() {
    for pack in std::fs::read_dir(support::root().join("packs")).unwrap() {
        for file in std::fs::read_dir(pack.unwrap().path()).unwrap() {
            let file = file.unwrap().path();
            if file.extension().is_some_and(|e| e == "wasm") {
                let bytes = std::fs::read(file).unwrap();
                assert!(!adlc_mutator::wasm::inspect(&bytes).unwrap().is_empty());
                assert!(
                    adlc_mutator::Mutator::load(
                        vec![adlc_mutator::Grammar {
                            name: "grammar.wasm".into(),
                            files: vec!["**".into()],
                            bytes
                        }],
                        &support::rules(serde_json::json!([]))
                    )
                    .is_ok()
                );
            }
        }
    }
}
