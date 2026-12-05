//! Test-only design for a registry of objects supported by each device profile.
//!
//! `model` describes request addressing and read results. `profiles` mirrors
//! the active registry entries. `tests` checks the migration and read planning.

mod model;
mod profiles;
mod tests;
