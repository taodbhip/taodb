//! A-1 回归锁 —— `Store::open` / `load_all` 失败必须包含**定位信息**
//!
//! 背景（见 `archive/internal-reports/C2_ROOT_CAUSE_ANALYSIS.md`）：v1.5 及更早，打开损坏的库只会抛出
//! 裸的 `I/O error: invalid data` —— 既没有库文件路径，也没有"失败在第几条"，
//! 用户无从判断是哪个项目、哪个库、哪条记录出了问题。
//!
//! `SECURITY.md` 把 *redb / storage-corruption bugs* 列为 **In scope**，
//! 因此可定位的错误信息是 taodb 职责的一部分，而非可选的体验优化。
//!
//! 本文件锁定三条契约：
//!   ① 目录创建失败 → 错误含路径 + 失败环节
//!   ② 库损坏导致打开失败 → 错误含库文件路径
//!   ③ 健康库：`db_path()` 可读、`last_error()` 为 None、`crc_mismatch_count()` 为 0

use taodb::Store;
use taodb::model::Memory;

#[test]
fn a1_dir_creation_failure_names_the_path() {
    // `/dev/null` 是文件不是目录 —— 在其下建目录必然失败（ENOTDIR）
    let bogus = "/dev/null/taodb-cannot-exist";
    let msg = match Store::open(bogus) {
        Ok(_) => panic!("该路径必须打不开"),
        Err(e) => format!("{e:#}"),
    };
    assert!(
        msg.contains("taodb-cannot-exist"),
        "错误必须包含出问题的路径，实际：{msg}"
    );
    assert!(
        msg.contains("创建 taodb 数据目录失败"),
        "错误必须说明失败环节，实际：{msg}"
    );
}

#[test]
fn a1_corrupt_db_open_failure_names_the_file() {
    let dir = tempdir::TempDir::new("taodb-a1-corrupt").expect("tempdir");
    let root = dir.path().to_path_buf();
    {
        let s = Store::open(&root).expect("open");
        s.put(&Memory::from_text("第1回 种子记录")).unwrap();
    } // drop：释放 redb 文件锁，再破坏文件（破坏顺序不能颠倒）

    let db_file = root.join("taodb.redb");
    let mut bytes = std::fs::read(&db_file).expect("read db");
    let head = 8192.min(bytes.len());
    for b in bytes.iter_mut().take(head) {
        *b = 0;
    }
    std::fs::write(&db_file, &bytes).expect("write db");

    let msg = match Store::open(&root) {
        Ok(_) => panic!("损坏的库必须打不开"),
        Err(e) => format!("{e:#}"),
    };
    assert!(
        msg.contains("taodb.redb") || msg.contains(root.to_str().unwrap()),
        "错误必须包含库文件路径，实际：{msg}"
    );
}

#[test]
fn a1_healthy_store_reports_path_and_no_error() {
    let dir = tempdir::TempDir::new("taodb-a1-healthy").expect("tempdir");
    let s = Store::open(dir.path()).expect("open");
    s.put(&Memory::from_text("第1回 正常记录")).unwrap();

    assert_eq!(
        s.db_path().file_name().and_then(|n| n.to_str()),
        Some("taodb.redb"),
        "db_path() 必须指向实际的库文件"
    );
    assert!(s.last_error().is_none(), "健康库不得留下错误记录：{:?}", s.last_error());
    assert_eq!(s.crc_mismatch_count(), 0, "健康库的所有记录都应通过 CRC32 校验");
}

#[test]
fn a1_corrupt_error_chain_is_readable() {
    // 错误链必须能一层层读出来（供 `{:#}` 与 `source()` 消费）
    match Store::open("/dev/null/taodb-chain-check") {
        Ok(_) => panic!("必须失败"),
        Err(err) => {
            let depth = err.chain().count();
            assert!(depth >= 1, "错误链至少一层，实际 {depth}");
            assert!(
                !err.to_string().is_empty(),
                "错误的 Display 不得为空 —— 此前会只剩裸的底层 IO 文本"
            );
        }
    }
}
