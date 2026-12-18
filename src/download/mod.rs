// SPDX-License-Identifier: GPL-3.0-only
//! The download pipeline: the media library's argv, its progress lines, the
//! queue that runs it, and the finished file's name (spec §7.3–§7.5).

pub mod args;
pub mod finish;
pub mod progress;
pub mod queue;
