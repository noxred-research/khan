//! Copies only source execution metadata around an already-issued backend fork.
//! The caller must obtain cursor/start/session together from their genuine owner;
//! this function does not create native state, a helper start or source evidence.
