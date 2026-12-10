use khan::{
    check::LanguageProfile,
    modules::ModuleLimits,
    package::{BuildIdentity, PackageLimits, TargetProfile, resolve},
};
use std::{
    fs,
    sync::atomic::{AtomicUsize, Ordering},
};

#[test]
fn owning_wasm_packages_cannot_inherit_the_copy_only_lock_contract() {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let root = loop {
        let path = std::env::temp_dir().join(format!(
            "khan-owning-lock-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        match fs::create_dir(&path) {
            Ok(()) => break path,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => panic!("{e}"),
        }
    };
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join("Khan.toml"), "schema_version = 4\nname = \"owning\"\nversion = \"0.1.0\"\nentry = \"main\"\npublish = false\nlanguage_profile = \"data-types-experiment-0\"\n[sources]\nmain = \"src/main.kh\"\n").unwrap();
    fs::write(root.join("src/main.kh"), "module main; record Owner {value Buffer<i64>} fn main() effects [allocation trap] {1 buffer.new record.new Owner drop}").unwrap();
    let limits = ModuleLimits {
        language_profile: LanguageProfile::DataTypesExperiment0,
        ..Default::default()
    };
    let identity = BuildIdentity::new(&"a".repeat(64), TargetProfile::Wasm).unwrap();
    let mut snapshot = resolve(&root, &root, &identity, &PackageLimits::default()).unwrap();
    let old_copy_lock = snapshot.lock_bytes().to_vec();
    let error = snapshot.compile(&limits).unwrap_err();
    assert_eq!(error.diagnostic.code, "P104");
    assert!(error.diagnostic.message.contains("owning"));
    snapshot.prepare_contract(&limits).unwrap();
    snapshot.compile(&limits).unwrap();
    assert_eq!(
        snapshot
            .validate_lock_bytes(&old_copy_lock)
            .unwrap_err()
            .code,
        "P205"
    );
    let lock = String::from_utf8(snapshot.lock_bytes().to_vec()).unwrap();
    for forged in [
        lock.replace("owning-records-wasm-0", "copy-records-wasm-0"),
        lock.replace("ownership-contract\towning-records-v1\n", ""),
    ] {
        assert_eq!(
            snapshot
                .validate_lock_bytes(forged.as_bytes())
                .unwrap_err()
                .code,
            "P205"
        );
    }
    fs::remove_dir_all(&root).unwrap();
}
