//! The NT4 server's state: the topic table (name → id, type, properties,
//! publishers and the last value) and every connected client, with the
//! protocol's messages handled in memory. No sockets here: each client has a
//! bounded queue its connection thread drains ([`crate::net`]).
//!
//! What it implements of NT4.1: `publish`, `unpublish`, `setproperties`,
//! `subscribe` (exact names or prefixes, `topicsonly`), `unsubscribe`;
//! `announce`, `unannounce` and `properties` back; values relayed to every
//! matching subscriber and the last one kept for late subscribers; and time
//! sync. Not implemented: `periodic` rate limiting (values go out as they
//! come), `all` (every value is sent anyway), persistence across restarts and
//! RPC. A topic goes away with its last publisher unless it is `retained`
//! or `persistent`.
//!
//! Web clients ([`Server::connect_web`]) are not NT clients: they get every
//! value under one prefix as the page's JSON ([`crate::web`]).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::mpsc::{SyncSender, TrySendError};
use std::time::Instant;

use rmpv::Value as Mp;
use serde_json::{json, Map, Value as Json};

use crate::frame::{self, ValueFrame, TIME_SYNC_ID};
use crate::web;

/// What a connection thread sends to its client.
#[derive(Clone, Debug, PartialEq)]
pub enum Out {
    Text(String),
    Binary(Vec<u8>),
}

/// Limits that keep one client from using up the board.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub max_nt_clients: usize,
    pub max_web_clients: usize,
    pub max_topics: usize,
    pub max_name_len: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { max_nt_clients: 16, max_web_clients: 4, max_topics: 4096, max_name_len: 512 }
    }
}

struct Topic {
    id: i64,
    type_string: String,
    properties: Map<String, Json>,
    /// (client, pubuid) for every publisher.
    publishers: BTreeSet<(u64, i64)>,
    /// The last value: timestamp µs, type id, value.
    last: Option<(i64, u8, Mp)>,
}

impl Topic {
    fn kept_without_publishers(&self) -> bool {
        let on = |k: &str| self.properties.get(k).and_then(Json::as_bool).unwrap_or(false);
        on("retained") || on("persistent")
    }
}

struct Sub {
    patterns: Vec<String>,
    prefix: bool,
    topics_only: bool,
}

impl Sub {
    fn matches(&self, name: &str) -> bool {
        self.patterns.iter().any(|p| if self.prefix { name.starts_with(p.as_str()) } else { name == p })
    }
}

enum Kind {
    Nt {
        /// pubuid → topic name.
        pubs: BTreeMap<i64, String>,
        subs: BTreeMap<i64, Sub>,
        /// Topic ids this client has been told about.
        announced: BTreeSet<i64>,
    },
    Web {
        prefix: String,
    },
}

struct Client {
    name: String,
    kind: Kind,
    /// `None` once the client fell too far behind: its thread then closes it.
    tx: Option<SyncSender<Out>>,
}

impl Client {
    fn send(&mut self, m: Out) {
        if let Some(tx) = &self.tx {
            match tx.try_send(m) {
                Ok(()) => {}
                Err(TrySendError::Full(_)) => {
                    eprintln!("nt-web: {} is not keeping up, dropping it", self.name);
                    self.tx = None;
                }
                Err(TrySendError::Disconnected(_)) => self.tx = None,
            }
        }
    }

    /// Does any subscription want this topic, and its values too?
    fn wants(&self, name: &str) -> (bool, bool) {
        match &self.kind {
            Kind::Nt { subs, .. } => {
                let mut topic = false;
                let mut values = false;
                for s in subs.values().filter(|s| s.matches(name)) {
                    topic = true;
                    values |= !s.topics_only;
                }
                (topic, values)
            }
            Kind::Web { prefix } => {
                let w = name.starts_with(prefix.as_str());
                (w, w)
            }
        }
    }
}

/// Counts for the page's status line and for tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub nt_clients: usize,
    pub web_clients: usize,
    pub publishers: usize,
    pub topics: usize,
}

/// The server.
pub struct Server {
    topics: BTreeMap<String, Topic>,
    next_topic_id: i64,
    clients: BTreeMap<u64, Client>,
    next_client: u64,
    epoch: Instant,
    limits: Limits,
}

impl Default for Server {
    fn default() -> Self {
        Server::new(Limits::default())
    }
}

impl Server {
    pub fn new(limits: Limits) -> Server {
        Server {
            topics: BTreeMap::new(),
            next_topic_id: 1,
            clients: BTreeMap::new(),
            next_client: 1,
            epoch: Instant::now(),
            limits,
        }
    }

    /// The server's clock, µs. Never 0 (a 0 timestamp from a client means
    /// "stamp it now").
    pub fn now_us(&self) -> i64 {
        self.epoch.elapsed().as_micros() as i64 + 1
    }

    pub fn stats(&self) -> Stats {
        let mut s = Stats { topics: self.topics.len(), ..Stats::default() };
        for c in self.clients.values() {
            match c.kind {
                Kind::Nt { .. } => s.nt_clients += 1,
                Kind::Web { .. } => s.web_clients += 1,
            }
        }
        s.publishers = self
            .topics
            .values()
            .flat_map(|t| t.publishers.iter().map(|(c, _)| *c))
            .collect::<BTreeSet<_>>()
            .len();
        s
    }

    /// A topic's type and last value, if it exists.
    pub fn value(&self, name: &str) -> Option<(&str, Option<&Mp>)> {
        self.topics.get(name).map(|t| (t.type_string.as_str(), t.last.as_ref().map(|l| &l.2)))
    }

    /// Whether a client is still being served (false after it fell behind).
    pub fn alive(&self, id: u64) -> bool {
        self.clients.get(&id).is_some_and(|c| c.tx.is_some())
    }

    /// A new NT client; `None` when the server is full.
    pub fn connect_nt(&mut self, name: &str, tx: SyncSender<Out>) -> Option<u64> {
        if self.stats().nt_clients >= self.limits.max_nt_clients {
            return None;
        }
        let kind = Kind::Nt { pubs: BTreeMap::new(), subs: BTreeMap::new(), announced: BTreeSet::new() };
        Some(self.add_client(name, kind, tx))
    }

    /// A new web client for everything under `prefix`. It is sent `hello` and
    /// the last value of every topic it covers. `None` when the server is full.
    pub fn connect_web(&mut self, prefix: &str, tx: SyncSender<Out>) -> Option<u64> {
        if self.stats().web_clients >= self.limits.max_web_clients {
            return None;
        }
        let id = self.add_client("web", Kind::Web { prefix: prefix.to_string() }, tx);
        let mut msgs = vec![web::hello(prefix, self.stats())];
        for (name, t) in self.topics.range(prefix.to_string()..).take_while(|(n, _)| n.starts_with(prefix)) {
            if let Some((ts, _, v)) = &t.last {
                msgs.push(web::value(name, &t.type_string, *ts, v));
            }
        }
        if let Some(c) = self.clients.get_mut(&id) {
            for m in msgs {
                c.send(Out::Text(m));
            }
        }
        Some(id)
    }

    fn add_client(&mut self, name: &str, kind: Kind, tx: SyncSender<Out>) -> u64 {
        let id = self.next_client;
        self.next_client += 1;
        self.clients.insert(id, Client { name: name.to_string(), kind, tx: Some(tx) });
        id
    }

    /// A client went away: everything it published is unpublished.
    pub fn disconnect(&mut self, id: u64) {
        let Some(c) = self.clients.remove(&id) else { return };
        if let Kind::Nt { pubs, .. } = c.kind {
            for (pubuid, name) in pubs {
                self.drop_publisher(id, pubuid, &name);
            }
        }
    }

    /// A text frame from an NT client: a JSON array of `{method, params}`.
    pub fn handle_text(&mut self, id: u64, text: &str) -> Result<(), String> {
        let msgs: Json = serde_json::from_str(text).map_err(|e| format!("not JSON: {e}"))?;
        let Json::Array(msgs) = msgs else { return Err("a text frame is not a JSON array".into()) };
        let mut errors = Vec::new();
        for m in &msgs {
            let method = m.get("method").and_then(Json::as_str).unwrap_or("");
            let params = m.get("params").unwrap_or(&Json::Null);
            let r = match method {
                "publish" => self.publish(id, params),
                "unpublish" => self.unpublish(id, params),
                "setproperties" => self.set_properties(params),
                "subscribe" => self.subscribe(id, params),
                "unsubscribe" => self.unsubscribe(id, params),
                other => Err(format!("unknown method {other:?}")),
            };
            if let Err(e) = r {
                errors.push(e);
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("; "))
        }
    }

    /// A binary frame from an NT client: time sync and values.
    pub fn handle_binary(&mut self, id: u64, data: &[u8]) -> Result<(), String> {
        let frames = frame::decode(data)?;
        let now = self.now_us();
        for f in frames {
            if f.id == TIME_SYNC_ID {
                let reply = frame::time_sync_reply(&f, now);
                if let Some(c) = self.clients.get_mut(&id) {
                    c.send(Out::Binary(reply));
                }
                continue;
            }
            let name = match self.clients.get(&id).map(|c| &c.kind) {
                Some(Kind::Nt { pubs, .. }) => pubs.get(&f.id).cloned(),
                _ => None,
            };
            // A value for a pubuid not (or no longer) published is dropped,
            // as ntcore does.
            let Some(name) = name else { continue };
            let ts = if f.timestamp_us == 0 { now } else { f.timestamp_us };
            self.set_value(&name, ts, f.type_id, f.value);
        }
        Ok(())
    }

    fn set_value(&mut self, name: &str, ts: i64, type_id: u8, value: Mp) {
        let Some(t) = self.topics.get_mut(name) else { return };
        let topic_id = t.id;
        let type_string = t.type_string.clone();
        let mut bin: Option<Vec<u8>> = None;
        let mut text: Option<String> = None;
        for c in self.clients.values_mut() {
            if !c.wants(name).1 {
                continue;
            }
            let out = match &c.kind {
                Kind::Nt { announced, .. } if announced.contains(&topic_id) => {
                    Out::Binary(
                        bin.get_or_insert_with(|| {
                            frame::encode(&ValueFrame { id: topic_id, timestamp_us: ts, type_id, value: value.clone() })
                        })
                        .clone(),
                    )
                }
                Kind::Nt { .. } => continue,
                Kind::Web { .. } => {
                    Out::Text(text.get_or_insert_with(|| web::value(name, &type_string, ts, &value)).clone())
                }
            };
            c.send(out);
        }
        t.last = Some((ts, type_id, value));
    }

    fn publish(&mut self, id: u64, p: &Json) -> Result<(), String> {
        let name = p.get("name").and_then(Json::as_str).ok_or("publish without a name")?;
        let pubuid = p.get("pubuid").and_then(Json::as_i64).ok_or("publish without a pubuid")?;
        let type_string = p.get("type").and_then(Json::as_str).ok_or("publish without a type")?;
        if name.len() > self.limits.max_name_len || type_string.len() > self.limits.max_name_len {
            return Err("topic name or type too long".into());
        }
        let props = p.get("properties").and_then(Json::as_object).cloned().unwrap_or_default();
        match self.clients.get(&id).map(|c| &c.kind) {
            Some(Kind::Nt { pubs, .. }) if pubs.contains_key(&pubuid) => {
                return Err(format!("pubuid {pubuid} is already published"));
            }
            Some(Kind::Nt { .. }) => {}
            _ => return Err("not an NT client".into()),
        }
        if !self.topics.contains_key(name) {
            if self.topics.len() >= self.limits.max_topics {
                return Err(format!("more than {} topics", self.limits.max_topics));
            }
            let tid = self.next_topic_id;
            self.next_topic_id += 1;
            let t = Topic {
                id: tid,
                type_string: type_string.to_string(),
                properties: props,
                publishers: BTreeSet::new(),
                last: None,
            };
            self.topics.insert(name.to_string(), t);
        }
        // A second publisher with another type keeps the topic's first type,
        // as ntcore does; its values are relayed with their own type ids.
        let topic = self.topics.get_mut(name).expect("inserted above");
        topic.publishers.insert((id, pubuid));
        if let Some(Client { kind: Kind::Nt { pubs, .. }, .. }) = self.clients.get_mut(&id) {
            pubs.insert(pubuid, name.to_string());
        }
        self.announce(name, Some((id, pubuid)));
        Ok(())
    }

    /// Tells every client that wants `name` (and, with its pubuid, the one
    /// publishing it) that the topic exists.
    fn announce(&mut self, name: &str, publisher: Option<(u64, i64)>) {
        let Some(t) = self.topics.get(name) else { return };
        for (cid, c) in self.clients.iter_mut() {
            let pubuid = publisher.filter(|(p, _)| p == cid).map(|(_, u)| u);
            let wants = c.wants(name).0;
            let Kind::Nt { announced, .. } = &mut c.kind else { continue };
            if !(wants || pubuid.is_some()) || (announced.contains(&t.id) && pubuid.is_none()) {
                continue;
            }
            announced.insert(t.id);
            let mut params = json!({
                "name": name, "id": t.id, "type": t.type_string, "properties": t.properties,
            });
            if let Some(u) = pubuid {
                params["pubuid"] = json!(u);
            }
            c.send(Out::Text(json!([{ "method": "announce", "params": params }]).to_string()));
        }
    }

    fn unpublish(&mut self, id: u64, p: &Json) -> Result<(), String> {
        let pubuid = p.get("pubuid").and_then(Json::as_i64).ok_or("unpublish without a pubuid")?;
        let name = match self.clients.get_mut(&id).map(|c| &mut c.kind) {
            Some(Kind::Nt { pubs, .. }) => pubs.remove(&pubuid),
            _ => None,
        };
        let name = name.ok_or_else(|| format!("pubuid {pubuid} is not published"))?;
        self.drop_publisher(id, pubuid, &name);
        Ok(())
    }

    fn drop_publisher(&mut self, id: u64, pubuid: i64, name: &str) {
        let gone = match self.topics.get_mut(name) {
            Some(t) => {
                t.publishers.remove(&(id, pubuid));
                t.publishers.is_empty() && !t.kept_without_publishers()
            }
            None => false,
        };
        if gone {
            self.remove_topic(name);
        }
    }

    fn remove_topic(&mut self, name: &str) {
        let Some(t) = self.topics.remove(name) else { return };
        for c in self.clients.values_mut() {
            let msg = match &mut c.kind {
                Kind::Nt { announced, .. } => {
                    if !announced.remove(&t.id) {
                        continue;
                    }
                    json!([{ "method": "unannounce", "params": { "name": name, "id": t.id } }]).to_string()
                }
                Kind::Web { prefix } => {
                    if !name.starts_with(prefix.as_str()) {
                        continue;
                    }
                    web::gone(name)
                }
            };
            c.send(Out::Text(msg));
        }
    }

    fn set_properties(&mut self, p: &Json) -> Result<(), String> {
        let name = p.get("name").and_then(Json::as_str).ok_or("setproperties without a name")?;
        let update = p.get("update").and_then(Json::as_object).ok_or("setproperties without an update")?;
        let t = self.topics.get_mut(name).ok_or_else(|| format!("no topic {name}"))?;
        for (k, v) in update {
            if v.is_null() {
                t.properties.remove(k);
            } else {
                t.properties.insert(k.clone(), v.clone());
            }
        }
        let tid = t.id;
        let msg = json!([{ "method": "properties", "params": { "name": name, "ack": true, "update": update } }]).to_string();
        for c in self.clients.values_mut() {
            if matches!(&c.kind, Kind::Nt { announced, .. } if announced.contains(&tid)) {
                c.send(Out::Text(msg.clone()));
            }
        }
        if t.publishers.is_empty() && !t.kept_without_publishers() {
            self.remove_topic(name);
        }
        Ok(())
    }

    fn subscribe(&mut self, id: u64, p: &Json) -> Result<(), String> {
        let subuid = p.get("subuid").and_then(Json::as_i64).ok_or("subscribe without a subuid")?;
        let patterns: Vec<String> = p
            .get("topics")
            .and_then(Json::as_array)
            .ok_or("subscribe without topics")?
            .iter()
            .filter_map(|t| t.as_str())
            .filter(|t| t.len() <= self.limits.max_name_len)
            .take(256)
            .map(str::to_string)
            .collect();
        let opt = |k: &str| p.get("options").and_then(|o| o.get(k)).and_then(Json::as_bool).unwrap_or(false);
        let sub = Sub { patterns, prefix: opt("prefix"), topics_only: opt("topicsonly") };
        let names: Vec<String> = self.topics.keys().filter(|n| sub.matches(n)).cloned().collect();
        let topics_only = sub.topics_only;
        match self.clients.get_mut(&id).map(|c| &mut c.kind) {
            Some(Kind::Nt { subs, .. }) => {
                if subs.len() >= 1024 && !subs.contains_key(&subuid) {
                    return Err("too many subscriptions".into());
                }
                subs.insert(subuid, sub);
            }
            _ => return Err("not an NT client".into()),
        }
        for name in names {
            self.announce(&name, None);
            if topics_only {
                continue;
            }
            let Some(t) = self.topics.get(&name) else { continue };
            if let (Some((ts, type_id, v)), Some(c)) = (&t.last, self.clients.get_mut(&id)) {
                let f = ValueFrame { id: t.id, timestamp_us: *ts, type_id: *type_id, value: v.clone() };
                c.send(Out::Binary(frame::encode(&f)));
            }
        }
        Ok(())
    }

    fn unsubscribe(&mut self, id: u64, p: &Json) -> Result<(), String> {
        let subuid = p.get("subuid").and_then(Json::as_i64).ok_or("unsubscribe without a subuid")?;
        if let Some(Client { kind: Kind::Nt { subs, .. }, .. }) = self.clients.get_mut(&id) {
            subs.remove(&subuid);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{sync_channel, Receiver};

    fn nt(s: &mut Server) -> (u64, Receiver<Out>) {
        let (tx, rx) = sync_channel(256);
        (s.connect_nt("test", tx).unwrap(), rx)
    }

    fn drain(rx: &Receiver<Out>) -> Vec<Out> {
        rx.try_iter().collect()
    }

    fn texts(out: &[Out]) -> Vec<Json> {
        out.iter()
            .filter_map(|o| match o {
                Out::Text(t) => Some(serde_json::from_str::<Json>(t).unwrap()),
                _ => None,
            })
            .collect()
    }

    fn values(out: &[Out]) -> Vec<ValueFrame> {
        out.iter()
            .filter_map(|o| match o {
                Out::Binary(b) => Some(frame::decode(b).unwrap()),
                _ => None,
            })
            .flatten()
            .collect()
    }

    fn publish(s: &mut Server, id: u64, name: &str, ty: &str, pubuid: i64) {
        let m = json!([{ "method": "publish", "params": { "name": name, "type": ty, "pubuid": pubuid, "properties": {} } }]);
        s.handle_text(id, &m.to_string()).unwrap();
    }

    fn set(s: &mut Server, id: u64, pubuid: i64, ts: i64, type_id: u8, v: Mp) {
        s.handle_binary(id, &frame::encode(&ValueFrame { id: pubuid, timestamp_us: ts, type_id, value: v })).unwrap();
    }

    #[test]
    fn publish_set_and_the_table() {
        let mut s = Server::default();
        let (p, prx) = nt(&mut s);
        publish(&mut s, p, "/Catalyst/Demo/Bench/mem_bw", "double", 0);
        // The publisher hears its own topic announced, with its pubuid.
        let a = texts(&drain(&prx));
        assert_eq!(a[0][0]["method"], "announce");
        assert_eq!(a[0][0]["params"]["pubuid"], 0);
        assert_eq!(a[0][0]["params"]["type"], "double");
        set(&mut s, p, 0, 77, 1, Mp::F64(3.2));
        assert_eq!(s.value("/Catalyst/Demo/Bench/mem_bw"), Some(("double", Some(&Mp::F64(3.2)))));
        assert_eq!(s.stats(), Stats { nt_clients: 1, web_clients: 0, publishers: 1, topics: 1 });
        // A value on a pubuid nobody published is dropped.
        set(&mut s, p, 9, 77, 1, Mp::F64(1.0));
        assert_eq!(s.stats().topics, 1);
        // Publishing the same pubuid twice is an error.
        let m = json!([{ "method": "publish", "params": { "name": "/x", "type": "int", "pubuid": 0 } }]);
        assert!(s.handle_text(p, &m.to_string()).is_err());
    }

    #[test]
    fn time_sync_is_answered_with_the_server_clock() {
        let mut s = Server::default();
        let (p, prx) = nt(&mut s);
        s.handle_binary(p, &catalyst_nt::time_sync_frame(1000)).unwrap();
        let v = values(&drain(&prx));
        assert_eq!(v.len(), 1);
        assert_eq!((v[0].id, v[0].value.as_i64()), (-1, Some(1000)));
        assert!(v[0].timestamp_us > 0);
    }

    #[test]
    fn subscribers_get_announces_and_values() {
        let mut s = Server::default();
        let (p, _prx) = nt(&mut s);
        publish(&mut s, p, "/Catalyst/Demo/IMU/AccelX", "double", 0);
        set(&mut s, p, 0, 10, 1, Mp::F64(9.8));
        // A late subscriber gets the announce and the last value.
        let (sub, srx) = nt(&mut s);
        let m = json!([{ "method": "subscribe", "params": { "topics": ["/Catalyst/"], "subuid": 1, "options": { "prefix": true } } }]);
        s.handle_text(sub, &m.to_string()).unwrap();
        let out = drain(&srx);
        let a = texts(&out);
        assert_eq!(a[0][0]["params"]["name"], "/Catalyst/Demo/IMU/AccelX");
        assert!(a[0][0]["params"].get("pubuid").is_none(), "only the publisher sees its pubuid");
        let id = a[0][0]["params"]["id"].as_i64().unwrap();
        assert_eq!(values(&out), vec![ValueFrame { id, timestamp_us: 10, type_id: 1, value: Mp::F64(9.8) }]);
        // New topics and values arrive as they are published.
        publish(&mut s, p, "/Catalyst/Demo/Summary", "string", 1);
        set(&mut s, p, 1, 0, 4, Mp::from("hi"));
        let out = drain(&srx);
        assert_eq!(texts(&out)[0][0]["params"]["name"], "/Catalyst/Demo/Summary");
        let v = values(&out);
        assert_eq!(v[0].value, Mp::from("hi"));
        assert!(v[0].timestamp_us > 0, "a 0 timestamp is stamped by the server");
        // A topic outside the subscription is not sent.
        publish(&mut s, p, "/SmartDashboard/x", "double", 2);
        set(&mut s, p, 2, 5, 1, Mp::F64(1.0));
        assert!(drain(&srx).is_empty());
        // topicsonly: announces, no values.
        let (t, trx) = nt(&mut s);
        let m = json!([{ "method": "subscribe", "params": { "topics": ["/SmartDashboard/x"], "subuid": 1, "options": { "topicsonly": true } } }]);
        s.handle_text(t, &m.to_string()).unwrap();
        let out = drain(&trx);
        assert_eq!(texts(&out).len(), 1);
        assert!(values(&out).is_empty());
    }

    #[test]
    fn unpublish_and_disconnect_remove_the_topic_unless_retained() {
        let mut s = Server::default();
        let (p, _prx) = nt(&mut s);
        let (sub, srx) = nt(&mut s);
        let m = json!([{ "method": "subscribe", "params": { "topics": [""], "subuid": 1, "options": { "prefix": true } } }]);
        s.handle_text(sub, &m.to_string()).unwrap();
        publish(&mut s, p, "/a", "double", 0);
        let m = json!([{ "method": "publish", "params": { "name": "/.schema/struct:Pose2d", "type": "structschema", "pubuid": 1, "properties": { "retained": true } } }]);
        s.handle_text(p, &m.to_string()).unwrap();
        drain(&srx);
        s.handle_text(p, r#"[{"method":"unpublish","params":{"pubuid":0}}]"#).unwrap();
        assert_eq!(s.value("/a"), None);
        assert_eq!(texts(&drain(&srx))[0][0]["method"], "unannounce");
        s.disconnect(p);
        assert!(s.value("/.schema/struct:Pose2d").is_some(), "retained outlives its publisher");
        assert_eq!(s.stats().publishers, 0);
        // Clearing retained on a topic with no publisher removes it.
        s.handle_text(sub, r#"[{"method":"setproperties","params":{"name":"/.schema/struct:Pose2d","update":{"retained":null}}}]"#)
            .unwrap();
        assert!(s.value("/.schema/struct:Pose2d").is_none());
        let t = texts(&drain(&srx));
        assert_eq!((t[0][0]["method"].as_str(), t[1][0]["method"].as_str()), (Some("properties"), Some("unannounce")));
    }

    #[test]
    fn web_clients_get_json_under_their_prefix() {
        let mut s = Server::default();
        let (p, _prx) = nt(&mut s);
        publish(&mut s, p, "/Catalyst/Demo/Pose", "struct:Pose2d", 0);
        set(&mut s, p, 0, 5, 5, Mp::Binary(catalyst_nt::pose2d_bytes(1.0, 2.0, 0.5).to_vec()));
        let (tx, wrx) = sync_channel(64);
        let w = s.connect_web("/Catalyst/Demo/", tx).unwrap();
        let t = texts(&drain(&wrx));
        assert_eq!(t[0]["type"], "hello");
        assert_eq!(t[1]["type"], "value");
        assert_eq!(t[1]["topic"], "/Catalyst/Demo/Pose");
        assert_eq!(t[1]["value"]["x"], 1.0);
        assert_eq!(t[1]["value"]["theta"], 0.5);
        publish(&mut s, p, "/Other", "double", 1);
        set(&mut s, p, 1, 5, 1, Mp::F64(1.0));
        assert!(drain(&wrx).is_empty(), "outside the prefix");
        s.disconnect(p);
        assert_eq!(texts(&drain(&wrx))[0]["type"], "gone");
        s.disconnect(w);
        assert_eq!(s.stats(), Stats::default());
    }

    #[test]
    fn a_client_that_falls_behind_is_dropped_not_waited_for() {
        let mut s = Server::default();
        let (p, _prx) = nt(&mut s);
        let (tx, _slow) = sync_channel(2);
        let w = s.connect_web("/", tx).unwrap();
        publish(&mut s, p, "/a", "double", 0);
        for i in 0..10 {
            set(&mut s, p, 0, 1, 1, Mp::F64(i as f64));
        }
        assert!(!s.alive(w));
        assert!(s.alive(p));
    }

    #[test]
    fn limits_and_bad_input() {
        let mut s = Server::new(Limits { max_nt_clients: 1, max_web_clients: 1, max_topics: 1, max_name_len: 16 });
        let (p, _prx) = nt(&mut s);
        let (tx, _rx) = sync_channel(4);
        assert!(s.connect_nt("second", tx.clone()).is_none());
        assert!(s.connect_web("/", tx.clone()).is_some());
        assert!(s.connect_web("/", tx).is_none());
        publish(&mut s, p, "/a", "double", 0);
        let m = json!([{ "method": "publish", "params": { "name": "/b", "type": "double", "pubuid": 1 } }]);
        assert!(s.handle_text(p, &m.to_string()).is_err(), "topic limit");
        let m = json!([{ "method": "publish", "params": { "name": "/a-very-long-topic-name", "type": "double", "pubuid": 2 } }]);
        assert!(s.handle_text(p, &m.to_string()).is_err(), "name limit");
        assert!(s.handle_text(p, "{}").is_err());
        assert!(s.handle_text(p, "not json").is_err());
        assert!(s.handle_text(p, r#"[{"method":"explode"}]"#).is_err());
        assert!(s.handle_binary(p, &[0xc1]).is_err());
    }
}
