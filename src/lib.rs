//! Freedive core library.
//!
//! Freedive is a standalone computer-control agent for Windows 10. The whole
//! application (HUD, voice loop, planner, perception, policy and automation) is
//! written in Rust. Neural-network inference runs in-process via Candle; no
//! Python runtime, browser UI, ChatGPT app, Ollama daemon or helper server is used.

pub mod agent;
pub mod brain;
pub mod cancel;
pub mod commands;
pub mod config;
pub mod desktop;
pub mod event;
pub mod models;
pub mod overlay;
pub mod paths;
pub mod perception;
pub mod safety;
pub mod speech;
pub mod vision;

#[cfg(windows)]
pub mod win;

pub use config::Config;

use std::sync::{Mutex, MutexGuard, RwLock, RwLockReadGuard, RwLockWriteGuard};

/// Lock a mutex, recovering the value even if another worker panicked.
pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}

pub fn read<T>(lock: &RwLock<T>) -> RwLockReadGuard<'_, T> {
    lock.read().unwrap_or_else(|poison| poison.into_inner())
}

pub fn write<T>(lock: &RwLock<T>) -> RwLockWriteGuard<'_, T> {
    lock.write().unwrap_or_else(|poison| poison.into_inner())
}
