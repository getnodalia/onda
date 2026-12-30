// SPDX-License-Identifier: MIT OR Apache-2.0
//! Reading a command's JSON parameters. Everything here is untrusted.

use onda_time::{MAX_TICK, PPQ, Tick};
use serde_json::Value;

use crate::{CommandError, err};

#[derive(Debug)]
pub struct Params<'a>(pub &'a Value);

impl Params<'_> {
    fn get(&self, key: &str) -> Option<&Value> {
        self.0.get(key).filter(|v| !v.is_null())
    }

    pub fn has(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    fn missing<T>(key: &str, kind: &str) -> Result<T, CommandError> {
        err(format!("\"{key}\" must be {kind}"))
    }

    pub fn opt_str(&self, key: &str) -> Result<Option<&str>, CommandError> {
        match self.get(key) {
            None => Ok(None),
            Some(Value::String(s)) => Ok(Some(s)),
            Some(_) => Self::missing(key, "text"),
        }
    }

    pub fn str(&self, key: &str) -> Result<&str, CommandError> {
        self.opt_str(key)?
            .map_or_else(|| Self::missing(key, "text"), Ok)
    }

    pub fn opt_number(&self, key: &str) -> Result<Option<f64>, CommandError> {
        match self.get(key) {
            None => Ok(None),
            Some(v) => match v.as_f64() {
                Some(n) if n.is_finite() => Ok(Some(n)),
                _ => Self::missing(key, "a number"),
            },
        }
    }

    pub fn number(&self, key: &str) -> Result<f64, CommandError> {
        self.opt_number(key)?
            .map_or_else(|| Self::missing(key, "a number"), Ok)
    }

    pub fn opt_id(&self, key: &str) -> Result<Option<u64>, CommandError> {
        match self.get(key) {
            None => Ok(None),
            Some(v) => v
                .as_u64()
                .map_or_else(|| Self::missing(key, "a whole number"), |n| Ok(Some(n))),
        }
    }

    pub fn id(&self, key: &str) -> Result<u64, CommandError> {
        self.opt_id(key)?
            .map_or_else(|| Self::missing(key, "a whole number"), Ok)
    }

    pub fn byte(&self, key: &str, max: u8) -> Result<u8, CommandError> {
        match u8::try_from(self.id(key)?) {
            Ok(v) if v <= max => Ok(v),
            _ => err(format!("\"{key}\" must be between 0 and {max}")),
        }
    }

    pub fn opt_bool(&self, key: &str) -> Result<Option<bool>, CommandError> {
        match self.get(key) {
            None => Ok(None),
            Some(Value::Bool(b)) => Ok(Some(*b)),
            Some(_) => Self::missing(key, "true or false"),
        }
    }

    /// A time given in beats (quarter notes).
    pub fn opt_time(&self, key: &str) -> Result<Option<Tick>, CommandError> {
        self.opt_number(key)?.map(beats).transpose()
    }

    pub fn time(&self, key: &str) -> Result<Tick, CommandError> {
        beats(self.number(key)?)
    }
}

/// Beats to ticks, refusing what is negative or out of range.
pub fn beats(value: f64) -> Result<Tick, CommandError> {
    let ticks = (value * PPQ as f64).round();
    if ticks >= 0.0 && ticks <= MAX_TICK as f64 {
        Ok(ticks as Tick)
    } else {
        err("a time is out of range")
    }
}

pub fn to_beats(tick: Tick) -> f64 {
    tick as f64 / PPQ as f64
}
