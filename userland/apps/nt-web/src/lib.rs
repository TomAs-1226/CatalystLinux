//! # nt-web
//!
//! The Catalyst Arc's own NetworkTables 4.1 server, and a web page that shows
//! what is published under `/Catalyst/Demo` (catalyst-demo's benchmarks,
//! fused pose and IMU) in any browser on the robot network.
//!
//! * `ws://<arc>:5810/nt/<client>`: NT4.1 (subprotocol
//!   `v4.1.networktables.first.wpi.edu`, or 4.0's `networktables.first.wpi.edu`).
//!   JSON text frames carry `publish` / `unpublish` / `setproperties` /
//!   `subscribe` / `unsubscribe` from clients and `announce` / `unannounce` /
//!   `properties` from the server; MessagePack binary frames carry values
//!   `[id, µs, type, value]`, and `[-1, 0, type, client µs]` is answered with
//!   the server's clock. catalyst-nt's `Publisher` and AdvantageScope- or
//!   OutlineViewer-style subscribers can connect.
//! * `http://<arc>:5806/`: the page (compiled in, nothing from the internet),
//!   and `ws://<arc>:5806/ws` its own JSON feed.
//!
//! Layers: [`frame`] (the MessagePack value frames), [`server`] (the topic
//! table and the protocol, no sockets), [`web`] (values as JSON for the page),
//! [`http`] (request heads, responses, the page), [`net`] (sockets and threads).

#![forbid(unsafe_code)]

pub mod frame;
pub mod http;
pub mod net;
pub mod server;
pub mod web;

pub use server::{Out, Server};
