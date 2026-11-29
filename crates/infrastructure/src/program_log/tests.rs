use super::*;

#[test]
fn ring_caps_rows_bytes_and_page_size_with_exclusive_cursors() {
    let mut ring = Ring::new();
    let line = ProgramLogLine {
        seq: 0,
        ts_ms: 0,
        text: "test".to_owned(),
        replace_last: false,
    };
    ring.append(vec![line.clone(); MAX_LINES + 2]);
    let first = ring.snapshot(Some(0), 2);
    assert_eq!((first.first_seq, first.next_seq), (3, 10_003));
    assert_eq!(
        first.lines.iter().map(|line| line.seq).collect::<Vec<_>>(),
        [3, 4]
    );
    assert_eq!(ring.snapshot(Some(4), 1).lines[0].seq, 5);
    assert_eq!(ring.snapshot(None, 2).lines[0].seq, 10_001);
    assert!(ring.snapshot(Some(10_002), 2).lines.is_empty());
    assert!(ring.snapshot(Some(10_003), 2).lines.is_empty());

    let log = ProgramLog::new(PathBuf::new(), Arc::default());
    log.ring().append(vec![line; MAX_PAGE + 1]);
    assert_eq!(log.snapshot(None, Some(MAX_PAGE + 1)).lines.len(), MAX_PAGE);

    for _ in 0..3 {
        ring.append(vec![ProgramLogLine {
            seq: 0,
            ts_ms: 0,
            text: "a".repeat(MAX_BYTES / 2),
            replace_last: false,
        }]);
    }
    assert_eq!(ring.lines.len(), 2);
    assert_eq!(ring.bytes, MAX_BYTES);
    assert_eq!(ring.next_seq, 10_006);
}

mod file_io {
    use std::{
        fs::{self, OpenOptions},
        io::Write,
        path::Path,
    };

    use super::*;

    const CANARY: &str = "canary-token-0123456789abcdef";

    fn append(path: &Path, text: impl AsRef<[u8]>) {
        OpenOptions::new()
            .append(true)
            .open(path)
            .unwrap()
            .write_all(text.as_ref())
            .unwrap();
    }

    #[tokio::test]
    async fn split_ansi_utf8_and_carriage_return_updates_normalize_across_polls() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("combined.log");
        fs::write(&path, b"startup\r\nold\rolder\rlatest\n\x1b[3").unwrap();
        let redactor = Redactor::default();
        redactor.register_secret(CANARY);
        let mut tail = tail::Tail::default();
        let lines = tail.read(&path, &redactor).await.unwrap();
        assert_eq!(rows(&lines), [("startup", false), ("latest", false)]);

        append(&path, b"1m\r10%");
        assert_eq!(
            rows(&tail.read(&path, &redactor).await.unwrap()),
            [("\x1b[31m10%", false)]
        );
        append(&path, b"\r\x1b[0m20%\r");
        assert_eq!(
            rows(&tail.read(&path, &redactor).await.unwrap()),
            [("\x1b[0m20%", true)]
        );
        append(&path, b"100%\nsecond\r");
        assert_eq!(
            rows(&tail.read(&path, &redactor).await.unwrap()),
            [("100%", true), ("second", false)]
        );
        append(
            &path,
            format!("\n{}\x1b[32m{}\x1b[0m ", &CANARY[..7], &CANARY[7..]),
        );
        append(&path, b"\xff\xc3");
        assert!(tail.read(&path, &redactor).await.unwrap().is_empty());
        append(&path, b"\xa9\n");
        assert_eq!(
            rows(&tail.read(&path, &redactor).await.unwrap()),
            [("[REDACTED] �é", false)]
        );
        append(
            &path,
            b"\x1b[38;2;255;32;0mred\x1b[0m\x1b[2J\x1b]0;title\x07\n",
        );
        assert_eq!(
            rows(&tail.read(&path, &redactor).await.unwrap()),
            [("\x1b[38;2;255;32;0mred\x1b[0m", false)]
        );
        append(&path, b"\r\x1b[33m30%");
        assert_eq!(
            rows(&tail.read(&path, &redactor).await.unwrap()),
            [("\x1b[33m30%", false)]
        );
        append(&path, b"\r\x1b[32m60%\x1b[0m");
        assert_eq!(
            rows(&tail.read(&path, &redactor).await.unwrap()),
            [("\x1b[32m60%\x1b[0m", true)]
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn warm_start_suppresses_partial_head_and_download_streams_older_lines() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("combined.log");
        fs::write(
            &path,
            format!(
                "Authorization: Bearer {CANARY}\r\n{}\nvisible\nfinal token={CANARY}",
                "a".repeat(tail::WARM_BYTES as usize)
            ),
        )
        .unwrap();
        let redactor = Arc::new(Redactor::default());
        let mut tail = tail::Tail::default();
        let lines = tail.read(&path, &redactor).await.unwrap();
        assert_eq!(rows(&lines), [("visible", false)]);

        let log = ProgramLog::new(path, redactor);
        let mut download = log.download().await.unwrap();
        assert_eq!(
            download.next_chunk().await.unwrap().unwrap(),
            "Authorization: [REDACTED]\r\n"
        );
        assert_eq!(
            download.next_chunk().await.unwrap().unwrap().len(),
            tail::WARM_BYTES as usize + 1
        );
        assert_eq!(download.next_chunk().await.unwrap().unwrap(), "visible\n");
        assert_eq!(
            download.next_chunk().await.unwrap().unwrap(),
            "final token=[REDACTED]"
        );
        assert!(download.next_chunk().await.unwrap().is_none());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn copy_truncate_regrowth_and_replacement_keep_the_cursor_monotonic() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("combined.log");
        fs::write(&path, "original\nunfinished").unwrap();
        let redactor = Redactor::default();
        let mut ring = Ring::new();
        let mut tail = tail::Tail::default();
        let initial = ring.append(tail.read(&path, &redactor).await.unwrap());
        assert_eq!(rows(&initial), [("original", false)]);

        fs::write(&path, "same inode, rewritten and regrown\n").unwrap();
        let rewritten = ring.append(tail.read(&path, &redactor).await.unwrap());
        assert_eq!(
            rows(&rewritten),
            [("same inode, rewritten and regrown", false)]
        );
        assert_eq!(rewritten[0].seq, 2);

        let replacement = dir.path().join("replacement");
        fs::write(&replacement, b"new file\n").unwrap();
        fs::rename(replacement, &path).unwrap();
        let rotated = ring.append(tail.read(&path, &redactor).await.unwrap());
        assert_eq!(rows(&rotated), [("new file", false)]);
        assert_eq!(rotated[0].seq, 3);
    }

    fn rows(lines: &[ProgramLogLine]) -> Vec<(&str, bool)> {
        lines
            .iter()
            .map(|line| (line.text.as_str(), line.replace_last))
            .collect()
    }
}
