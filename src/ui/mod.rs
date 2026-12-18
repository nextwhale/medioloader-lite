// SPDX-License-Identifier: GPL-3.0-only
//! The app's own views (spec §6.1): the browser shell here, the media panel
//! (Task 15), the download sidebar (Task 16) and settings (Task 17) beside it.

/// The first-run notice and the startup theme/language (spec §11, §14; plan
/// Task 19).
pub mod first_run;
pub mod panel;
pub mod pro_prompt;
/// The settings page (spec §5, plan Task 17).
pub mod settings; // Task 17
pub mod shell;
/// The download column (spec §5.3, plan Task 16).
pub mod sidebar;
/// The passive update notice (spec §10; plan Task 19).
pub mod update_notice; // Task 16
