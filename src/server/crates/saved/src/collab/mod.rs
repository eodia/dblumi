//! The collaborative editing of `collab/collab-server.ts`: one Yjs document per
//! open saved query (text `sql`, array `chat`), kept in sync with y-websocket
//! clients through the y-protocols sync and awareness messages.

pub mod awareness;
mod auth;
mod room;
mod ws;

pub use room::Hub;
pub use ws::collab_socket;
