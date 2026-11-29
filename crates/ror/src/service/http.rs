//! Minimal HTTP/1.1 for the local render service: one request per connection, Content-Length
//! bodies only.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};

pub struct Request {
	pub method: String,
	pub path: String,
	pub headers: Vec<(String, String)>,
	pub body: Vec<u8>,
}

impl Request {
	pub fn header(&self, name: &str) -> Option<&str> {
		header_of(&self.headers, name)
	}
}

fn header_of<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
	headers.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_str())
}

/// Maximum accepted HTTP request body size (512 MiB). Playbacks passed by path (`playbackFile`)
/// keep normal requests to a few kilobytes; over-limit bodies get a clear HTTP 413 refusal.
pub const MAX_BODY: usize = 512 << 20;

/// The most a request's head (its first line and header lines) may take: ror's clients send a few
/// hundred bytes. A longer one is refused once this much has come, nothing past it read.
pub const MAX_HEAD: usize = 64 << 10;

/// The most of an answer a client takes in: its body, or one line of an answer with notes. The largest
/// a service gives is rur's atlas as RGBA rows, 1 GiB at the largest texture (16384 x 16384).
pub const MAX_ANSWER: usize = 2 << 30;

/// Chunk size when streaming a request body from a local client.
const BODY_CHUNK: usize = 1 << 20;

/// How reading an HTTP request can fail.
#[derive(Debug)]
pub enum ReadError {
	/// `Content-Length` exceeded the configured body limit. `unread` is the number of body bytes
	/// not yet read from the socket (after what `BufReader` already pulled in while parsing headers).
	TooLarge { length: usize, limit: usize, unread: usize },
	/// The head (request line and headers) did not end within [`MAX_HEAD`] bytes.
	HeadTooLarge { limit: usize },
	/// Malformed HTTP, timeout, or I/O failure.
	Other(anyhow::Error),
}

impl ReadError {
	pub fn into_anyhow(self) -> anyhow::Error {
		match self {
			ReadError::TooLarge { length, limit, .. } => anyhow!("request body is {length} bytes, over the {limit}-byte limit"),
			ReadError::HeadTooLarge { limit } => anyhow!("request head is over the {limit}-byte limit"),
			ReadError::Other(error) => error,
		}
	}
}

impl From<anyhow::Error> for ReadError {
	fn from(error: anyhow::Error) -> Self {
		Self::Other(error)
	}
}

impl From<std::io::Error> for ReadError {
	fn from(error: std::io::Error) -> Self {
		Self::Other(error.into())
	}
}

pub fn read_request(stream: &TcpStream) -> Result<Request> {
	read_request_with_limit(stream, MAX_BODY).map_err(ReadError::into_anyhow)
}

pub fn read_request_with_limit(stream: &TcpStream, limit: usize) -> std::result::Result<Request, ReadError> {
	read_head(stream)?.read_body(limit)
}

/// A request whose head has been read and whose body has not ([`read_head`]): who sent it is told
/// before any of its body is taken in.
pub struct Head<'a> {
	pub method: String,
	pub path: String,
	pub headers: Vec<(String, String)>,
	/// The body's length (`Content-Length`, 0 without one).
	length: usize,
	reader: BufReader<&'a TcpStream>,
}

impl Head<'_> {
	pub fn header(&self, name: &str) -> Option<&str> {
		header_of(&self.headers, name)
	}

	/// The request, its body read: at most `limit` bytes, a longer one refused unread
	/// ([`ReadError::TooLarge`]).
	pub fn read_body(self, limit: usize) -> std::result::Result<Request, ReadError> {
		let Head { method, path, headers, length, mut reader } = self;
		if length > limit {
			let unread = length.saturating_sub(reader.buffer().len());
			return Err(ReadError::TooLarge { length, limit, unread });
		}
		// Stream the body in chunks so large payloads never pre-allocate gigabytes before bytes arrive.
		let mut body = Vec::with_capacity(length.min(BODY_CHUNK));
		let mut remaining = length;
		let mut chunk = vec![0u8; remaining.min(BODY_CHUNK)];
		while remaining > 0 {
			let want = remaining.min(chunk.len());
			let read = reader.read(&mut chunk[..want]).context("body")?;
			if read == 0 {
				return Err(anyhow!("unexpected EOF in request body ({} of {length} bytes read)", length - remaining).into());
			}
			body.extend_from_slice(&chunk[..read]);
			remaining -= read;
		}
		Ok(Request { method, path, headers, body })
	}
}

/// Reads a request's head, within [`MAX_HEAD`] bytes.
pub fn read_head(stream: &TcpStream) -> std::result::Result<Head<'_>, ReadError> {
	stream.set_read_timeout(Some(Duration::from_secs(30)))?;
	let mut reader = BufReader::new(stream);
	let mut left = MAX_HEAD;
	let mut line = String::new();
	if head_line(&mut reader, &mut line, &mut left, "request line")? == 0 {
		return Err(anyhow!("empty request").into());
	}
	let mut parts = line.split_whitespace();
	let method = parts.next().context("method")?.to_string();
	let path = parts.next().context("path")?.to_string();
	let mut headers = Vec::new();
	loop {
		if head_line(&mut reader, &mut line, &mut left, "header")? == 0 {
			return Err(anyhow!("incomplete headers").into());
		}
		let trimmed = line.trim_end();
		if trimmed.is_empty() {
			break;
		}
		if let Some((key, value)) = trimmed.split_once(':') {
			headers.push((key.trim().to_string(), value.trim().to_string()));
		}
		if headers.len() > 100 {
			return Err(anyhow!("too many headers").into());
		}
	}
	let length: usize = match header_of(&headers, "content-length") {
		Some(value) => value.parse().with_context(|| format!("invalid Content-Length {value:?}"))?,
		None => 0,
	};
	Ok(Head { method, path, headers, length, reader })
}

/// The next line of a request's head, within what is `left` of [`MAX_HEAD`]: the bytes read, 0 at the
/// stream's end.
fn head_line(reader: &mut BufReader<&TcpStream>, line: &mut String, left: &mut usize, what: &'static str) -> std::result::Result<usize, ReadError> {
	match line_within(reader, line, *left).context(what)? {
		Some(read) => {
			*left -= read;
			Ok(read)
		}
		None => Err(ReadError::HeadTooLarge { limit: MAX_HEAD }),
	}
}

/// Reads a line into `line` (cleared first), taking at most `limit` bytes: the bytes read, 0 at the
/// stream's end, or None when the line has not ended within them (nothing past them is read).
fn line_within(reader: &mut impl BufRead, line: &mut String, limit: usize) -> std::io::Result<Option<usize>> {
	line.clear();
	let read = reader.by_ref().take(limit as u64).read_line(line)?;
	Ok(if read == limit && !line.ends_with('\n') { None } else { Some(read) })
}

pub fn write_response(stream: &TcpStream, status: u16, content_type: &str, body: &[u8]) -> Result<()> {
	write_response_with_header(stream, status, content_type, None, body)
}

pub fn write_response_with_header(mut stream: &TcpStream, status: u16, content_type: &str, extra_header: Option<&str>, body: &[u8]) -> Result<()> {
	let reason = match status {
		200 => "OK",
		400 => "Bad Request",
		403 => "Forbidden",
		404 => "Not Found",
		409 => "Conflict",
		413 => "Payload Too Large",
		431 => "Request Header Fields Too Large",
		500 => "Internal Server Error",
		503 => "Service Unavailable",
		_ => "Status",
	};
	let extra = match extra_header {
		Some(line) => format!("{line}\r\n"),
		None => String::new(),
	};
	let head = format!("HTTP/1.1 {status} {reason}\r\n{extra}Content-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
	stream.write_all(head.as_bytes())?;
	stream.write_all(body)?;
	stream.flush()?;
	Ok(())
}

/// Writes an HTTP response and drains the client's unread bytes before closing so Windows does not
/// send a TCP RST (`os error 10053`) that drops the error body while a synchronous client is still
/// writing a large request body. When `expected_unread` is `Some(n)`, stops draining as soon as all
/// `n` remaining body bytes arrive (or the client closes), bounded by a 10 s safety cap.
pub fn write_response_and_close(stream: &TcpStream, status: u16, content_type: &str, body: &[u8]) -> Result<()> {
	write_response_and_drain(stream, status, content_type, body, None)
}

pub fn write_response_and_drain(stream: &TcpStream, status: u16, content_type: &str, body: &[u8], expected_unread: Option<usize>) -> Result<()> {
	let written = write_response(stream, status, content_type, body);
	let _ = stream.shutdown(Shutdown::Write);
	let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
	let deadline = Instant::now() + if expected_unread.is_some() { Duration::from_secs(10) } else { Duration::from_millis(250) };
	let mut sink = vec![0u8; 64 * 1024];
	let mut reader = stream;
	let mut remaining = expected_unread;
	while Instant::now() < deadline {
		if remaining == Some(0) {
			break;
		}
		let want = remaining.map_or(sink.len(), |left| left.min(sink.len()));
		match reader.read(&mut sink[..want]) {
			Ok(0) => break,
			Ok(n) => {
				if let Some(left) = &mut remaining {
					*left = left.saturating_sub(n);
				}
			}
			Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
			Err(_) => break,
		}
	}
	written
}

/// The type of an answer that carries notes ahead of it: a JSON line `{"note": "..."}` for each note, as
/// the job says it, then `{"status": <HTTP status>, "answer": <the answer>}` (service::Reply).
pub const NOTES: &str = "application/x-ror-notes";

/// Starts an answer that carries notes ([`NOTES`]); its status is the last line's.
pub fn begin_notes(stream: &TcpStream) -> Result<()> {
	begin_notes_with_header(stream, None)
}

pub fn begin_notes_with_header(mut stream: &TcpStream, extra_header: Option<&str>) -> Result<()> {
	let extra = match extra_header {
		Some(line) => format!("{line}\r\n"),
		None => String::new(),
	};
	stream.write_all(format!("HTTP/1.1 200 OK\r\n{extra}Content-Type: {NOTES}\r\nConnection: close\r\n\r\n").as_bytes())?;
	stream.flush()?;
	Ok(())
}

/// A note of an answer begun with [`begin_notes`].
pub fn write_note(mut stream: &TcpStream, text: &str) -> Result<()> {
	stream.write_all(format!("{}\n", serde_json::json!({ "note": text })).as_bytes())?;
	stream.flush()?;
	Ok(())
}

/// The last line of an answer begun with [`begin_notes`]: its status and `body` (JSON).
pub fn end_notes(mut stream: &TcpStream, status: u16, body: &[u8]) -> Result<()> {
	let mut line = format!("{{\"status\":{status},\"answer\":").into_bytes();
	line.extend_from_slice(body);
	line.extend_from_slice(b"}\n");
	stream.write_all(&line)?;
	stream.flush()?;
	Ok(())
}

/// Whether the other end has closed the connection (a request's client gone): a peek finds its end, or
/// an error, where an open one has nothing to read.
pub fn closed(stream: &TcpStream) -> bool {
	if stream.set_nonblocking(true).is_err() {
		return false;
	}
	let mut byte = [0u8; 1];
	let closed = match stream.peek(&mut byte) {
		Ok(read) => read == 0,
		Err(error) => error.kind() != std::io::ErrorKind::WouldBlock,
	};
	let _ = stream.set_nonblocking(false);
	closed
}

/// How a request to the local service went without an answer.
#[derive(Debug)]
pub enum Unanswered {
	/// Not sent: no connection, or it broke while the request went out (the service may have exited).
	NotSent(anyhow::Error),
	/// Sent, and no answer within the timeout: the job may still run there.
	TimedOut,
	/// Sent, and the connection closed or broke before the answer: the service exited or crashed.
	Closed(String),
}

/// A request to the local service whose answer may carry notes ([`NOTES`]): each is given to `hear` as
/// it comes, and the answer's status and body returned. `header` is the request's own header lines
/// (`X-ROR: 1` and what goes with it).
pub fn request_hearing(port: u16, method: &str, path: &str, header: &str, body: &[u8], timeout: Duration, hear: &mut dyn FnMut(&str)) -> std::result::Result<(u16, Vec<u8>), Unanswered> {
	request_hearing_tagged(port, method, path, header, body, timeout, hear).map(|(status, _, body)| (status, body))
}

/// [`request_hearing`], also returning the server's `X-ROR-Generation` header if present.
pub fn request_hearing_tagged(port: u16, method: &str, path: &str, header: &str, body: &[u8], timeout: Duration, hear: &mut dyn FnMut(&str)) -> std::result::Result<(u16, Option<String>, Vec<u8>), Unanswered> {
	let mut stream = TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(500))
		.with_context(|| format!("connecting to 127.0.0.1:{port}"))
		.map_err(Unanswered::NotSent)?;
	let setup = (|| -> Result<()> {
		stream.set_read_timeout(Some(timeout))?;
		stream.set_nodelay(true)?;
		Ok(())
	})();
	if let Err(error) = setup {
		return Err(Unanswered::NotSent(error));
	}
	let head = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{header}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
	let write_err = (|| -> std::io::Result<()> {
		stream.write_all(head.as_bytes())?;
		stream.write_all(body)?;
		stream.flush()?;
		Ok(())
	})()
	.err();
	if let Some(error) = write_err {
		// If the server rejected the request early and closed after writing an HTTP error response,
		// try reading that response before reporting a broken write.
		let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
		if let Ok(answer) = read_response_hearing(stream, hear) {
			return Ok(answer);
		}
		return Err(Unanswered::NotSent(error.into()));
	}
	read_response_hearing(stream, hear)
}

fn read_response_hearing(stream: TcpStream, hear: &mut dyn FnMut(&str)) -> std::result::Result<(u16, Option<String>, Vec<u8>), Unanswered> {
	let broke = |error: std::io::Error| match error.kind() {
		std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => Unanswered::TimedOut,
		_ => Unanswered::Closed(error.to_string()),
	};
	let mut reader = BufReader::new(stream);
	let mut line = String::new();
	let mut left = MAX_HEAD;
	let mut head_line = |reader: &mut BufReader<TcpStream>, line: &mut String| -> std::result::Result<usize, Unanswered> {
		match line_within(reader, line, left).map_err(broke)? {
			Some(read) => {
				left -= read;
				Ok(read)
			}
			None => Err(Unanswered::Closed(format!("an answer whose head is over {MAX_HEAD} bytes"))),
		}
	};
	if head_line(&mut reader, &mut line)? == 0 {
		return Err(Unanswered::Closed("no answer".into()));
	}
	let status: u16 = line.split_whitespace().nth(1).and_then(|code| code.parse().ok()).ok_or_else(|| Unanswered::Closed(format!("a broken answer: {line:?}")))?;
	let (mut length, mut content_type, mut generation) = (None, None, None);
	loop {
		if head_line(&mut reader, &mut line)? == 0 {
			return Err(Unanswered::Closed("the answer ended in its head".into()));
		}
		let trimmed = line.trim_end();
		if trimmed.is_empty() {
			break;
		}
		if let Some((key, value)) = trimmed.split_once(':') {
			if key.trim().eq_ignore_ascii_case("content-length") {
				length = value.trim().parse::<usize>().ok();
			} else if key.trim().eq_ignore_ascii_case("content-type") {
				content_type = Some(value.trim().to_ascii_lowercase());
			} else if key.trim().eq_ignore_ascii_case(super::GENERATION) {
				generation = Some(value.trim().to_string());
			}
		}
	}
	if content_type.as_deref() == Some(NOTES) {
		loop {
			match line_within(&mut reader, &mut line, MAX_ANSWER).map_err(broke)? {
				Some(0) => return Err(Unanswered::Closed("the answer ended after its notes, before its last line".into())),
				Some(_) => {}
				None => return Err(Unanswered::Closed(format!("an answer with a line over {MAX_ANSWER} bytes"))),
			}
			let value: serde_json::Value = serde_json::from_str(line.trim()).map_err(|error| Unanswered::Closed(format!("a broken note line ({error}): {:?}", line.trim())))?;
			if let Some(note) = value.get("note").and_then(|note| note.as_str()) {
				hear(note);
			} else if let Some(status) = value.get("status").and_then(|status| status.as_u64()) {
				let answer = serde_json::to_vec(value.get("answer").unwrap_or(&serde_json::Value::Null)).map_err(|error| Unanswered::Closed(error.to_string()))?;
				return Ok((status as u16, generation, answer));
			}
		}
	}
	let body = answer_body(&mut reader, length).map_err(broke)?;
	Ok((status, generation, body))
}

/// An answer's body: `length` bytes (`Content-Length`), or what comes until the connection closes, at
/// most [`MAX_ANSWER`] either way. Taken in as it comes: a length the answer gives is not allocated
/// ahead of its bytes.
fn answer_body(reader: &mut impl Read, length: Option<usize>) -> std::io::Result<Vec<u8>> {
	let too_large = |length: String| std::io::Error::new(std::io::ErrorKind::InvalidData, format!("an answer of {length} bytes, over the {MAX_ANSWER}-byte limit"));
	if let Some(length) = length
		&& length > MAX_ANSWER
	{
		return Err(too_large(length.to_string()));
	}
	let want = length.unwrap_or(MAX_ANSWER + 1);
	let mut body = Vec::with_capacity(length.map_or(0, |length| length.min(BODY_CHUNK)));
	reader.by_ref().take(want as u64).read_to_end(&mut body)?;
	match length {
		Some(length) if body.len() < length => Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, format!("the answer ended after {} of its {length} bytes", body.len()))),
		None if body.len() > MAX_ANSWER => Err(too_large("more than that".into())),
		_ => Ok(body),
	}
}

/// A request to the local service; returns the status and body.
pub fn request(port: u16, method: &str, path: &str, body: &[u8], timeout: Duration) -> Result<(u16, Vec<u8>)> {
	request_as(port, method, path, "X-ROR: 1", body, timeout)
}

/// A request to a local service that wants `header` (`X-ROR: 1` for ror's, `X-RUR: 1` for rur's).
pub fn request_as(port: u16, method: &str, path: &str, header: &str, body: &[u8], timeout: Duration) -> Result<(u16, Vec<u8>)> {
	request_typed(port, method, path, header, body, timeout).map(|(status, _, body)| (status, body))
}

/// [`request_as`], with the answer's Content-Type.
pub fn request_typed(port: u16, method: &str, path: &str, header: &str, body: &[u8], timeout: Duration) -> Result<(u16, Option<String>, Vec<u8>)> {
	let mut stream = TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(500)).with_context(|| format!("connecting to 127.0.0.1:{port}"))?;
	stream.set_read_timeout(Some(timeout))?;
	stream.set_nodelay(true)?;
	let head = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{header}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
	stream.write_all(head.as_bytes())?;
	stream.write_all(body)?;
	stream.flush()?;
	let mut reader = BufReader::new(stream);
	let mut line = String::new();
	let mut left = MAX_HEAD;
	let mut head_line = |reader: &mut BufReader<TcpStream>, line: &mut String, what: &'static str| -> Result<()> {
		let read = line_within(reader, line, left).context(what)?.ok_or_else(|| anyhow!("an answer whose head is over {MAX_HEAD} bytes"))?;
		left -= read;
		Ok(())
	};
	head_line(&mut reader, &mut line, "status line")?;
	let status: u16 = line.split_whitespace().nth(1).and_then(|code| code.parse().ok()).ok_or_else(|| anyhow!("bad status line {line:?}"))?;
	let (mut length, mut content_type) = (None, None);
	loop {
		head_line(&mut reader, &mut line, "header")?;
		let trimmed = line.trim_end();
		if trimmed.is_empty() {
			break;
		}
		if let Some((key, value)) = trimmed.split_once(':') {
			if key.trim().eq_ignore_ascii_case("content-length") {
				length = value.trim().parse::<usize>().ok();
			} else if key.trim().eq_ignore_ascii_case("content-type") {
				content_type = Some(value.trim().to_ascii_lowercase());
			}
		}
	}
	let body = answer_body(&mut reader, length)?;
	Ok((status, content_type, body))
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::net::TcpListener;

	/// A listener that answers each connection with the next of `answers` as it is, after reading the
	/// request: its end of the connection closed after it when `close`, else kept until its client
	/// closes it.
	fn answering(answers: Vec<(Vec<u8>, bool)>) -> (u16, std::thread::JoinHandle<()>) {
		let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
		let port = listener.local_addr().unwrap().port();
		let server = std::thread::spawn(move || {
			for (answer, close) in answers {
				let (mut stream, _) = listener.accept().unwrap();
				read_request(&stream).unwrap();
				let _ = stream.write_all(&answer);
				if close {
					let _ = stream.shutdown(Shutdown::Write);
				}
				stream.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
				let _ = stream.read_to_end(&mut Vec::new());
			}
		});
		(port, server)
	}

	/// A client takes in what its service answers within bounds: a Content-Length is not allocated
	/// before its bytes come, and a head that does not end is not read on. (Whatever listens on the
	/// port a record names answers: a stale record's may be another program's.)
	#[test]
	fn a_client_takes_an_answer_within_bounds() {
		let endless = format!("HTTP/1.1 200 OK\r\nX-Pad: {}", "a".repeat(MAX_HEAD + 1024)).into_bytes();
		let lying = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{{}}", usize::MAX).into_bytes();
		let (port, server) = answering(vec![(lying.clone(), false), (endless.clone(), false), (lying, false), (endless, false)]);
		let started = Instant::now();
		for _ in 0..2 {
			match request_hearing(port, "POST", "/render", "X-ROR: 1", b"{}", Duration::from_secs(10), &mut |_| {}) {
				Err(Unanswered::Closed(why)) => assert!(why.contains(" over "), "{why}"),
				other => panic!("an answer past the bounds is refused: {other:?}"),
			}
		}
		for _ in 0..2 {
			let error = request_typed(port, "POST", "/render", "X-ROR: 1", b"{}", Duration::from_secs(10)).expect_err("an answer past the bounds is refused");
			assert!(format!("{error:#}").contains(" over "), "{error:#}");
		}
		assert!(started.elapsed() < Duration::from_secs(10), "refused once past the bounds, without waiting for more: {:?}", started.elapsed());
		server.join().unwrap();
	}

	/// An answer within the bounds reads as before: by its length, or to its end without one.
	#[test]
	fn a_client_reads_answers_by_length_or_to_their_end() {
		let (port, server) = answering(vec![
			(b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\n\r\n{\"ok\":true}".to_vec(), false),
			(b"HTTP/1.1 404 Not Found\r\nConnection: close\r\n\r\n{\"error\":1}".to_vec(), true),
			(b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 4\r\n\r\nrows".to_vec(), false),
		]);
		let answer = request_hearing(port, "GET", "/health", "X-ROR: 1", b"", Duration::from_secs(10), &mut |_| {}).unwrap();
		assert_eq!(answer, (200, br#"{"ok":true}"#.to_vec()));
		let answer = request_hearing(port, "GET", "/missing", "X-ROR: 1", b"", Duration::from_secs(10), &mut |_| {}).unwrap();
		assert_eq!(answer, (404, br#"{"error":1}"#.to_vec()));
		let answer = request_typed(port, "POST", "/render", "X-RUR: 1", b"{}", Duration::from_secs(10)).unwrap();
		assert_eq!(answer, (200, Some("text/plain".to_string()), b"rows".to_vec()));
		server.join().unwrap();
	}

	/// A request's head is read within MAX_HEAD bytes, a longer one refused without reading on.
	#[test]
	fn a_request_head_is_read_within_its_limit() {
		let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
		let port = listener.local_addr().unwrap().port();
		let client = std::thread::spawn(move || {
			let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
			let _ = stream.write_all(format!("GET /{} HTTP/1.1", "a".repeat(MAX_HEAD + 1024)).as_bytes());
			let _ = stream.read_to_end(&mut Vec::new());
		});
		let (stream, _) = listener.accept().unwrap();
		let started = Instant::now();
		assert!(matches!(read_head(&stream), Err(ReadError::HeadTooLarge { limit: MAX_HEAD })));
		assert!(started.elapsed() < Duration::from_secs(10));
		drop(stream);
		client.join().unwrap();
	}
}
