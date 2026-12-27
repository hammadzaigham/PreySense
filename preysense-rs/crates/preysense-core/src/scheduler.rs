//! Shared demand-driven background scheduler consolidating recurring tasks,
//! event-driven wakeups, coalesced config writes, and idle zero-polling.
//! Owned by Phase 1 Core worker.
