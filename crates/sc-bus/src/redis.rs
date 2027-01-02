//! The Redis driver (TODO-bus B6.1): Redis publish/subscribe, for a
//! deployment that already runs Redis.
//!
//! `bus = "redis"` with `redis_url` in the configuration file picks
//! [`RedisDualDriver`]: Redis with the polled table `_fd_bus` behind it, as
//! `NOTIFY` has it behind it under `auto`. A message is written to the table
//! and then published on Redis; a subscriber gets it from whichever is first
//! and drops the second copy by id. So:
//!
//! - losing Redis costs speed, never a hint: the table delivers within its
//!   poll interval, and no reconnect needs a resync;
//! - a command-line process that cannot reach Redis still reaches the servers;
//! - a node on another driver that reads the table (`auto`, `poll`) still
//!   hears this one, slowly (see [`crate::hearing`]).
//!
//! [`RedisDriver`] alone (no table) is there for an embedding that wants it;
//! it reports a resync after every reconnect, as [`crate::NotifyDriver`] does.
//!
//! # The channel
//!
//! Redis publish/subscribe is one namespace per server, whatever database
//! number the URL names. The channel is `feldspar_bus:{id}`, where the id is
//! made once per database and kept in `_fd_database_id`, so two installations
//! can share one Redis. A database restored from another's copy may carry its
//! id: the two then hear each other's hints, which costs re-reads, not
//! correctness.
//!
//! # The client
//!
//! A few commands of RESP2 over plain TCP: `AUTH`, `SUBSCRIBE`, `PUBLISH`,
//! `PING`. `rediss://` (TLS) and Unix sockets are not supported: reach Redis
//! over a private network, or a TLS tunnel such as stunnel. The subscribing
//! connection sends a `PING` every 15 s and reconnects when one goes
//! unanswered, so a connection that died silently is noticed.
//!
//! The URL holds a password: it is never logged, nor shown by `Debug`, nor
//! put in an error.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use sc_db::DatabaseDriver;
use sc_error::{Error, Result, Secret};
use sc_query::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::sync::{Mutex, OnceCell};

use crate::poll::{PollDriver, insert_statement, placeholder, run};
use crate::{BusDriver, Hub, Message, Pump, spawn_pump};

/// What every channel name begins with; the database's id follows.
pub const REDIS_CHANNEL_PREFIX: &str = "feldspar_bus:";

/// The table that holds the database's id.
pub const DATABASE_ID_TABLE: &str = "_fd_database_id";

const DEFAULT_PORT: u16 = 6379;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const REPLY_TIMEOUT: Duration = Duration::from_secs(5);
const PING_EVERY: Duration = Duration::from_secs(15);
/// The most one reply may weigh: far above a 1 KiB message.
const MAX_REPLY_BYTES: usize = 1 << 20;
const FIRST_BACKOFF: Duration = Duration::from_millis(100);
const MAX_BACKOFF: Duration = Duration::from_secs(5);

/// Where Redis is: `redis://[[user]:password@]host[:port][/db]`.
#[derive(Clone, PartialEq, Eq)]
pub struct RedisUrl {
    host: String,
    port: u16,
    user: Option<String>,
    password: Option<Secret<String>>,
}

impl std::fmt::Debug for RedisUrl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RedisUrl([redacted])")
    }
}

impl RedisUrl {
    /// Read `url`. An error never repeats it, since it may hold a password.
    pub fn parse(url: &str) -> Result<RedisUrl> {
        let url = url.trim();
        let Some(rest) = url.strip_prefix("redis://") else {
            return Err(Error::config(if url.starts_with("rediss://") {
                "`redis_url`: rediss:// (Redis over TLS) is not supported; reach Redis over a \
                 private network or a TLS tunnel such as stunnel, and give its redis:// address"
            } else {
                "`redis_url` must begin with redis:// (Unix sockets are not supported)"
            }));
        };
        if rest.contains(['?', '#']) {
            return Err(Error::config(
                "`redis_url` takes no query or fragment: redis://[[user]:password@]host[:port][/db]",
            ));
        }
        let (authority, db) = rest.split_once('/').unwrap_or((rest, ""));
        if !db.chars().all(|c| c.is_ascii_digit()) {
            return Err(Error::config(
                "`redis_url`: what follows the host is a database number",
            ));
        }
        let (userinfo, hostport) = match authority.rsplit_once('@') {
            Some((userinfo, hostport)) => (Some(userinfo), hostport),
            None => (None, authority),
        };
        let (user, password) = match userinfo {
            None => (None, None),
            Some(userinfo) => {
                let Some((user, password)) = userinfo.split_once(':') else {
                    return Err(Error::config(
                        "`redis_url`: give the password as redis://:password@host, or \
                         redis://user:password@host",
                    ));
                };
                let user = (!user.is_empty())
                    .then(|| percent_decode(user))
                    .transpose()?;
                (user, Some(Secret::new(percent_decode(password)?)))
            }
        };
        let (host, port) = split_host_port(hostport)?;
        Ok(RedisUrl {
            host,
            port,
            user,
            password,
        })
    }
}

fn split_host_port(hostport: &str) -> Result<(String, u16)> {
    let (host, port) = if let Some(v6) = hostport.strip_prefix('[') {
        let (host, after) = v6
            .split_once(']')
            .ok_or_else(|| Error::config("`redis_url`: an IPv6 host is missing its `]`"))?;
        (host, after.strip_prefix(':'))
    } else {
        match hostport.rsplit_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (hostport, None),
        }
    };
    if host.is_empty() {
        return Err(Error::config("`redis_url` names no host"));
    }
    let port = match port {
        None => DEFAULT_PORT,
        Some(port) => port
            .parse()
            .map_err(|_| Error::config("`redis_url`: the port is not a number"))?,
    };
    Ok((host.to_owned(), port))
}

fn percent_decode(text: &str) -> Result<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = bytes
                .get(i + 1..i + 3)
                .and_then(|h| std::str::from_utf8(h).ok())
                .and_then(|h| u8::from_str_radix(h, 16).ok())
                .ok_or_else(|| Error::config("`redis_url`: a `%` escape is not two hex digits"))?;
            out.push(hex);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| Error::config("`redis_url`: an escape is not UTF-8"))
}

// --- RESP ------------------------------------------------------------------

/// One reply.
#[derive(Debug, Clone, PartialEq)]
enum Frame {
    Simple(String),
    Error(String),
    Int(i64),
    Bulk(Option<Vec<u8>>),
    Array(Option<Vec<Frame>>),
}

impl Frame {
    fn text(&self) -> Option<&str> {
        match self {
            Frame::Simple(s) => Some(s),
            Frame::Bulk(Some(b)) => std::str::from_utf8(b).ok(),
            _ => None,
        }
    }
}

fn encode(args: &[&[u8]]) -> Vec<u8> {
    let mut out = format!("*{}\r\n", args.len()).into_bytes();
    for arg in args {
        out.extend_from_slice(format!("${}\r\n", arg.len()).as_bytes());
        out.extend_from_slice(arg);
        out.extend_from_slice(b"\r\n");
    }
    out
}

fn protocol(what: &str) -> Error {
    Error::msg(format!("Redis: {what}"))
}

/// The first frame of `buf` and how many bytes it took, or `None` when it is
/// not all there yet.
fn parse(buf: &[u8]) -> Result<Option<(Frame, usize)>> {
    let Some(end) = buf.windows(2).position(|w| w == b"\r\n") else {
        return Ok(None);
    };
    let line = std::str::from_utf8(&buf[1..end]).map_err(|_| protocol("a reply is not text"))?;
    let after = end + 2;
    let number = || -> Result<i64> {
        line.parse()
            .map_err(|_| protocol("a length is not a number"))
    };
    match buf.first() {
        Some(b'+') => Ok(Some((Frame::Simple(line.to_owned()), after))),
        Some(b'-') => Ok(Some((Frame::Error(line.to_owned()), after))),
        Some(b':') => Ok(Some((Frame::Int(number()?), after))),
        Some(b'$') => {
            let Ok(len) = usize::try_from(number()?) else {
                return Ok(Some((Frame::Bulk(None), after)));
            };
            if buf.len() < after + len + 2 {
                return Ok(None);
            }
            let body = buf[after..after + len].to_vec();
            Ok(Some((Frame::Bulk(Some(body)), after + len + 2)))
        }
        Some(b'*') => {
            let Ok(count) = usize::try_from(number()?) else {
                return Ok(Some((Frame::Array(None), after)));
            };
            let mut items = Vec::with_capacity(count.min(16));
            let mut at = after;
            for _ in 0..count {
                let Some((item, used)) = parse(&buf[at..])? else {
                    return Ok(None);
                };
                items.push(item);
                at += used;
            }
            Ok(Some((Frame::Array(Some(items)), at)))
        }
        _ => Err(protocol("a reply of an unknown kind")),
    }
}

/// One connection to Redis.
struct Conn {
    reader: OwnedReadHalf,
    writer: OwnedWriteHalf,
    buf: Vec<u8>,
}

impl Conn {
    async fn open(url: &RedisUrl) -> Result<Conn> {
        let stream = tokio::time::timeout(
            CONNECT_TIMEOUT,
            TcpStream::connect((url.host.as_str(), url.port)),
        )
        .await
        .map_err(|_| protocol("no connection within 5 s"))?
        .map_err(|e| protocol(&format!("cannot connect: {e}")))?;
        let _ = stream.set_nodelay(true);
        let (reader, writer) = stream.into_split();
        let mut conn = Conn {
            reader,
            writer,
            buf: Vec::new(),
        };
        if let Some(password) = &url.password {
            let mut args: Vec<&[u8]> = vec![b"AUTH"];
            if let Some(user) = &url.user {
                args.push(user.as_bytes());
            }
            args.push(password.expose_str().as_bytes());
            match conn.call(&args).await? {
                Frame::Simple(_) => {}
                Frame::Error(e) => {
                    return Err(Error::config(format!(
                        "Redis refused the credentials of `redis_url`: {e}"
                    )));
                }
                _ => return Err(protocol("an unexpected answer to AUTH")),
            }
        }
        Ok(conn)
    }

    async fn send(&mut self, args: &[&[u8]]) -> Result<()> {
        let bytes = encode(args);
        self.writer
            .write_all(&bytes)
            .await
            .map_err(|e| protocol(&format!("cannot write: {e}")))
    }

    /// The next frame. Cancel-safe: what was read stays in the buffer.
    async fn read(&mut self) -> Result<Frame> {
        loop {
            if let Some((frame, used)) = parse(&self.buf)? {
                self.buf.drain(..used);
                return Ok(frame);
            }
            if self.buf.len() > MAX_REPLY_BYTES {
                return Err(protocol("a reply over 1 MiB"));
            }
            let read = self
                .reader
                .read_buf(&mut self.buf)
                .await
                .map_err(|e| protocol(&format!("cannot read: {e}")))?;
            if read == 0 {
                return Err(protocol("the connection closed"));
            }
        }
    }

    async fn call(&mut self, args: &[&[u8]]) -> Result<Frame> {
        tokio::time::timeout(REPLY_TIMEOUT, async {
            self.send(args).await?;
            self.read().await
        })
        .await
        .map_err(|_| protocol("no answer within 5 s"))?
    }
}

// --- The channel -------------------------------------------------------------

/// Where a driver's channel name comes from.
enum Channel {
    Fixed(String),
    Database {
        db: Arc<dyn DatabaseDriver>,
        name: OnceCell<String>,
    },
}

impl Channel {
    async fn name(&self) -> Result<String> {
        match self {
            Channel::Fixed(name) => Ok(name.clone()),
            Channel::Database { db, name } => name
                .get_or_try_init(|| database_channel(db.as_ref()))
                .await
                .cloned(),
        }
    }
}

/// The channel of `db`: `feldspar_bus:{id}`, the id made the first time it
/// is asked for, in `_fd_database_id`.
pub async fn database_channel(db: &dyn DatabaseDriver) -> Result<String> {
    Ok(format!("{REDIS_CHANNEL_PREFIX}{}", database_id(db).await?))
}

async fn database_id(db: &dyn DatabaseDriver) -> Result<String> {
    let sqlite = db.dialect().is_sqlite();
    let read = format!("SELECT \"id\" FROM \"{DATABASE_ID_TABLE}\" WHERE \"key\" = 'database'");
    let found = |rows: &[sc_db::Row]| {
        rows.first().and_then(|row| match row.get_index(0) {
            Some(Value::Text(id)) => Some(id.clone()),
            _ => None,
        })
    };
    // Made here, the first time a process uses Redis: the only reader.
    let exists = if sqlite {
        format!("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = '{DATABASE_ID_TABLE}'")
    } else {
        format!("SELECT 1 WHERE to_regclass('\"{DATABASE_ID_TABLE}\"') IS NOT NULL")
    };
    if !run(db, &exists, Vec::new()).await?.is_empty() {
        if let Some(id) = found(&run(db, &read, Vec::new()).await?) {
            return Ok(id);
        }
    } else {
        let create = format!(
            "CREATE TABLE IF NOT EXISTS \"{DATABASE_ID_TABLE}\" (\
             \"key\" TEXT PRIMARY KEY NOT NULL, \"id\" TEXT NOT NULL)"
        );
        // Two processes making it at once: one of them fails, and reads.
        if let Err(e) = run(db, &create, Vec::new()).await {
            sc_log::log_verbose!("bus: making {DATABASE_ID_TABLE}: {e}");
        }
    }
    let insert = format!(
        "INSERT INTO \"{DATABASE_ID_TABLE}\" (\"key\", \"id\") VALUES ('database', {}) \
         ON CONFLICT (\"key\") DO NOTHING",
        placeholder(sqlite, 1)
    );
    run(
        db,
        &insert,
        vec![Value::Text(uuid::Uuid::new_v4().simple().to_string())],
    )
    .await?;
    found(&run(db, &read, Vec::new()).await?)
        .ok_or_else(|| Error::database(format!("{DATABASE_ID_TABLE} holds no id")))
}

// --- The drivers -------------------------------------------------------------

/// Redis publish/subscribe alone: a resync after every reconnect.
pub struct RedisDriver {
    url: Arc<RedisUrl>,
    channel: Arc<Channel>,
    hub: Arc<Hub>,
    pump: Pump,
    publisher: Mutex<Option<Conn>>,
    name: &'static str,
}

impl RedisDriver {
    /// A driver on `channel` of the Redis at `url`.
    pub fn new(url: RedisUrl, channel: impl Into<String>) -> RedisDriver {
        RedisDriver::with(url, Channel::Fixed(channel.into()), Hub::new(), "redis")
    }

    fn with(url: RedisUrl, channel: Channel, hub: Arc<Hub>, name: &'static str) -> RedisDriver {
        RedisDriver {
            url: Arc::new(url),
            channel: Arc::new(channel),
            hub,
            pump: Pump::new(),
            publisher: Mutex::new(None),
            name,
        }
    }

    /// The channel it publishes and subscribes on.
    pub async fn channel(&self) -> Result<String> {
        self.channel.name().await
    }

    fn start_listening(&self, resync_on_reconnect: bool) {
        let url = self.url.clone();
        let channel = self.channel.clone();
        let hub = self.hub.clone();
        let name = self.name;
        self.pump
            .start_once(|| spawn_pump(listen_loop(url, channel, hub, name, resync_on_reconnect)));
    }

    async fn publish_redis(&self, message: &Message) -> Result<()> {
        let channel = self.channel.name().await?;
        let payload = message.to_json();
        let mut slot = self.publisher.lock().await;
        for attempt in 0..2 {
            let conn = match slot.as_mut() {
                Some(conn) => conn,
                None => slot.insert(Conn::open(&self.url).await?),
            };
            match conn
                .call(&[b"PUBLISH", channel.as_bytes(), payload.as_bytes()])
                .await
            {
                Ok(Frame::Int(_)) => return Ok(()),
                Ok(Frame::Error(e)) => return Err(protocol(&format!("PUBLISH refused: {e}"))),
                Ok(_) => {
                    *slot = None;
                    return Err(protocol("an unexpected answer to PUBLISH"));
                }
                // A connection that closed while idle: once more, on a new one.
                Err(e) => {
                    *slot = None;
                    if attempt == 1 {
                        return Err(e);
                    }
                }
            }
        }
        Ok(())
    }
}

#[async_trait]
impl BusDriver for RedisDriver {
    fn name(&self) -> &'static str {
        self.name
    }

    async fn publish(&self, message: &Message) -> Result<()> {
        self.publish_redis(message).await
    }

    fn start(&self) {
        self.start_listening(true);
    }

    fn hub(&self) -> &Arc<Hub> {
        &self.hub
    }
}

async fn listen_loop(
    url: Arc<RedisUrl>,
    channel: Arc<Channel>,
    hub: Arc<Hub>,
    name: &'static str,
    resync_on_reconnect: bool,
) {
    let mut backoff = FIRST_BACKOFF;
    let mut first = true;
    let mut warned = false;
    loop {
        match subscribe(&url, &channel).await {
            Ok(conn) => {
                hub.set_connected(true);
                backoff = FIRST_BACKOFF;
                if std::mem::take(&mut warned) {
                    sc_log::log_info!("bus: the Redis subscription is back");
                }
                if !first && resync_on_reconnect {
                    hub.resync(name, "the Redis subscription reconnected");
                }
                first = false;
                let ended = receive(conn, &hub).await;
                hub.set_connected(false);
                sc_log::log_warn!("bus: the Redis subscription ended ({ended}); reconnecting");
                warned = true;
            }
            Err(e) => {
                hub.set_connected(false);
                if !warned {
                    sc_log::log_warn!("bus: cannot subscribe on Redis: {e}");
                    warned = true;
                }
                first = false;
            }
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(MAX_BACKOFF);
    }
}

async fn subscribe(url: &RedisUrl, channel: &Channel) -> Result<Conn> {
    let channel = channel.name().await?;
    let mut conn = Conn::open(url).await?;
    match conn.call(&[b"SUBSCRIBE", channel.as_bytes()]).await? {
        Frame::Array(Some(items)) if items.first().and_then(Frame::text) == Some("subscribe") => {
            Ok(conn)
        }
        Frame::Error(e) => Err(protocol(&format!("SUBSCRIBE refused: {e}"))),
        _ => Err(protocol("an unexpected answer to SUBSCRIBE")),
    }
}

/// Deliver what arrives on `conn` until it fails; why it ended.
async fn receive(mut conn: Conn, hub: &Hub) -> String {
    let mut ping = tokio::time::interval(PING_EVERY);
    ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    ping.tick().await;
    let mut waiting = false;
    loop {
        tokio::select! {
            frame = conn.read() => match frame {
                Ok(Frame::Array(Some(items))) => match items.first().and_then(Frame::text) {
                    Some("message") => {
                        if let Some(message) = items.get(2).and_then(Frame::text).and_then(Message::from_json) {
                            hub.deliver(message);
                        }
                    }
                    Some("pong") => waiting = false,
                    _ => {}
                },
                Ok(Frame::Error(e)) => return format!("Redis said: {e}"),
                Ok(_) => {}
                Err(e) => return e.message().to_owned(),
            },
            _ = ping.tick() => {
                if std::mem::replace(&mut waiting, true) {
                    return "no answer to a PING".to_owned();
                }
                if let Err(e) = conn.send(&[b"PING"]).await {
                    return e.message().to_owned();
                }
            }
        }
    }
}

/// Redis with the polled table behind it: what `bus = "redis"` picks.
pub struct RedisDualDriver {
    db: Arc<dyn DatabaseDriver>,
    hub: Arc<Hub>,
    redis: RedisDriver,
    poll: PollDriver,
    /// Whether a failed Redis publish was logged since the last one that worked.
    warned: AtomicBool,
}

impl RedisDualDriver {
    /// Redis at `url` and the table on `db`, on `db`'s channel.
    pub fn new(db: Arc<dyn DatabaseDriver>, url: RedisUrl) -> RedisDualDriver {
        let hub = Hub::new();
        let channel = Channel::Database {
            db: db.clone(),
            name: OnceCell::new(),
        };
        RedisDualDriver {
            redis: RedisDriver::with(url, channel, hub.clone(), "redis+poll"),
            poll: PollDriver::with_hub(db.clone(), hub.clone()),
            db,
            hub,
            warned: AtomicBool::new(false),
        }
    }

    /// Poll the table every `interval` instead of the default.
    pub fn with_poll_interval(mut self, interval: Duration) -> RedisDualDriver {
        self.poll = self.poll.with_interval(interval);
        self
    }

    /// The channel it publishes and subscribes on.
    pub async fn channel(&self) -> Result<String> {
        self.redis.channel().await
    }
}

#[async_trait]
impl BusDriver for RedisDualDriver {
    fn name(&self) -> &'static str {
        "redis+poll"
    }

    async fn publish(&self, message: &Message) -> Result<()> {
        // The row first: committed, it arrives whatever happens to Redis.
        let sqlite = self.db.dialect().is_sqlite();
        self.db
            .query(&insert_statement(sqlite, message))
            .await?
            .try_collect()
            .await?;
        match self.redis.publish_redis(message).await {
            Ok(()) => {
                if self.warned.swap(false, Ordering::Relaxed) {
                    sc_log::log_info!("bus: publishing on Redis works again");
                }
            }
            Err(e) => {
                if !self.warned.swap(true, Ordering::Relaxed) {
                    sc_log::log_warn!(
                        "bus: cannot publish on Redis ({e}); hints go through the table, \
                         within its poll interval"
                    );
                }
            }
        }
        Ok(())
    }

    fn start(&self) {
        // The table covers what a reconnect missed; a gap in it still resyncs.
        self.redis.start_listening(false);
        self.poll.start_reading("redis+poll");
    }

    fn hub(&self) -> &Arc<Hub> {
        &self.hub
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_url_is_read_and_never_shown() {
        let url = RedisUrl::parse("redis://app:s%40cret@cache.internal:6380/2").unwrap();
        assert_eq!(url.host, "cache.internal");
        assert_eq!(url.port, 6380);
        assert_eq!(url.user.as_deref(), Some("app"));
        assert_eq!(
            url.password.as_ref().map(Secret::expose_str),
            Some("s@cret")
        );
        assert_eq!(format!("{url:?}"), "RedisUrl([redacted])");

        let bare = RedisUrl::parse("redis://127.0.0.1").unwrap();
        assert_eq!((bare.port, bare.password.is_none()), (6379, true));
        let v6 = RedisUrl::parse("redis://:pw@[::1]:7000").unwrap();
        assert_eq!(
            (v6.host.as_str(), v6.port, v6.user.is_none()),
            ("::1", 7000, true)
        );
    }

    #[test]
    fn a_bad_url_is_refused_without_repeating_it() {
        for url in [
            "rediss://:hunter2@cache:6379",
            "http://:hunter2@cache",
            "redis://hunter2@cache",
            "redis://:hunter2@cache:port",
            "redis://:hunter2@",
            "redis://:hunter2@cache/x",
        ] {
            let e = RedisUrl::parse(url).unwrap_err().to_string();
            assert!(!e.contains("hunter2"), "{url}: {e}");
        }
        let tls = RedisUrl::parse("rediss://cache").unwrap_err().to_string();
        assert!(tls.contains("not supported"), "{tls}");
    }

    #[test]
    fn replies_are_parsed_whole_or_not_at_all() {
        let message = b"*3\r\n$7\r\nmessage\r\n$4\r\nchan\r\n$2\r\nhi\r\n";
        let (frame, used) = parse(message).unwrap().unwrap();
        assert_eq!(used, message.len());
        assert_eq!(
            frame,
            Frame::Array(Some(vec![
                Frame::Bulk(Some(b"message".to_vec())),
                Frame::Bulk(Some(b"chan".to_vec())),
                Frame::Bulk(Some(b"hi".to_vec())),
            ]))
        );
        for cut in 0..message.len() {
            assert_eq!(parse(&message[..cut]).unwrap(), None, "cut at {cut}");
        }
        assert_eq!(parse(b":5\r\n").unwrap(), Some((Frame::Int(5), 4)));
        assert_eq!(
            parse(b"-ERR no\r\n").unwrap(),
            Some((Frame::Error("ERR no".into()), 9))
        );
        assert_eq!(parse(b"$-1\r\n").unwrap(), Some((Frame::Bulk(None), 5)));
        assert!(parse(b"?\r\n").is_err());
        assert_eq!(
            encode(&[b"PUBLISH", b"c", b"x"]),
            b"*3\r\n$7\r\nPUBLISH\r\n$1\r\nc\r\n$1\r\nx\r\n".to_vec()
        );
    }
}
