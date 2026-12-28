use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use zephyr_core::api::download::{
    DownloadDestination, DownloadError, DownloadStatus, download_with_progress,
};

const TIMEOUT: Duration = Duration::from_secs(3);

fn wait_until(condition: impl Fn() -> bool) {
    let start = Instant::now();
    while !condition() {
        assert!(
            start.elapsed() < TIMEOUT,
            "timed out waiting for the download"
        );
        thread::sleep(Duration::from_millis(5));
    }
}

fn serve_once(reply: impl FnOnce(TcpStream) + Send + 'static) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(TIMEOUT)).unwrap();
        for line in BufReader::new(&stream).lines() {
            if line.unwrap().is_empty() {
                break;
            }
        }
        reply(stream);
    });
    (url, server)
}

#[test]
fn chunked_download_reports_progress_before_the_response_ends() {
    let (tx, rx) = mpsc::channel();
    let (url, server) = serve_once(move |mut stream| {
        rx.recv_timeout(TIMEOUT)
            .expect("the handle should be available before the response headers");
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n")
            .unwrap();
        rx.recv_timeout(TIMEOUT)
            .expect("the first chunk should be visible before the second is sent");
        stream.write_all(b"3\r\ndef\r\n0\r\n\r\n").unwrap();
    });

    let handle = download_with_progress(url, DownloadDestination::Memory);
    assert_eq!(handle.progress().status, DownloadStatus::Connecting);
    assert!(!handle.is_finished());
    tx.send(()).unwrap();
    wait_until(|| handle.progress().bytes_downloaded == 3);
    let partial = handle.progress();
    assert_eq!(partial.total_bytes, None);
    assert_eq!(partial.status, DownloadStatus::Downloading);
    assert!(partial.bytes_per_second > 0.0);
    assert!(partial.percent().is_none());
    assert!(!handle.is_finished());

    tx.send(()).unwrap();
    wait_until(|| handle.is_finished());
    let last = handle.progress();
    assert_eq!(last.total_bytes, None);
    assert_eq!(last.status, DownloadStatus::Completed);
    assert_eq!(last.bytes_downloaded, 6);
    assert_eq!(last.eta(), Some(Duration::ZERO));
    assert_eq!(handle.progress(), last);
    let result = handle.wait().unwrap();
    assert_eq!(result.as_bytes(), Some(b"abcdef".as_slice()));
    server.join().unwrap();
}

#[test]
fn empty_file_finishes_with_a_known_zero_length() {
    let (url, server) = serve_once(|mut stream| {
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
            .unwrap();
    });
    let path = std::env::temp_dir().join(format!("zephyr-empty-{}.bin", std::process::id()));
    let handle = download_with_progress(url, &path);
    wait_until(|| handle.is_finished());
    let end = handle.progress();
    let result = handle.wait().unwrap();
    assert_eq!(result.path(), Some(path.as_path()));
    assert_eq!(std::fs::metadata(&path).unwrap().len(), 0);
    std::fs::remove_file(&path).unwrap();
    assert_eq!(end.status, DownloadStatus::Completed);
    assert_eq!(end.total_bytes, Some(0));
    assert_eq!(end.percent(), Some(100.0));
    assert_eq!(end.bytes_per_second, 0.0);
    server.join().unwrap();
}

#[test]
fn truncated_download_removes_partial_file_without_reporting_completion() {
    let (url, server) = serve_once(|mut stream| {
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\nabc")
            .unwrap();
    });
    let path = std::env::temp_dir().join(format!("zephyr-truncated-{}.bin", std::process::id()));
    let handle = download_with_progress(url, &path);
    wait_until(|| handle.is_finished());
    let last = handle.progress();

    assert_eq!(last.bytes_downloaded, 3);
    assert_eq!(last.total_bytes, Some(6));
    assert_eq!(last.status, DownloadStatus::Failed);
    assert!(matches!(handle.wait(), Err(DownloadError::Io(_))));
    assert!(!path.exists());
    server.join().unwrap();
}
