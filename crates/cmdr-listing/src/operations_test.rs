//! Tests for the listing operations: cancel and the volume-backed start.

// ============================================================================
// Tests for streaming directory listing
// ============================================================================

#[test]
fn test_cancel_listing_sets_flag() {
    use super::testing::{TestEngine, test_listing_id};
    use std::sync::Arc;

    let engine = TestEngine::new();
    // Create a test listing ID and state
    let listing_id = test_listing_id("test-cancel-listing-12345");
    let state = engine.streaming_state();

    // Store it in the streaming state cache
    {
        let mut cache = engine.inner.streaming.write().unwrap();
        cache.insert(listing_id.clone(), Arc::clone(&state));
    }

    // Verify the token starts un-cancelled
    assert!(!state.cancel.is_cancelled());

    // Call cancel_listing
    engine.inner.cancel_listing(&listing_id);

    // Verify the token is now cancelled
    assert!(state.cancel.is_cancelled());
}

#[test]
fn test_cancel_listing_nonexistent_does_not_panic() {
    use super::testing::{TestEngine, test_listing_id};

    // Should not panic when listing doesn't exist
    TestEngine::new()
        .inner
        .cancel_listing(&test_listing_id("nonexistent-listing-id"));
}

#[test]
fn test_streaming_state_lifecycle() {
    use super::testing::{TestEngine, test_listing_id};
    use std::sync::Arc;

    let engine = TestEngine::new();
    // Create and register a streaming state
    let listing_id = test_listing_id("integration-test-lifecycle");
    let state = engine.streaming_state();

    // Insert into cache
    {
        let mut cache = engine.inner.streaming.write().unwrap();
        cache.insert(listing_id.clone(), Arc::clone(&state));
    }

    // Verify it exists in cache
    {
        let cache = engine.inner.streaming.read().unwrap();
        assert!(cache.contains_key(&listing_id));
    }

    // Cancel it
    engine.inner.cancel_listing(&listing_id);
    assert!(state.cancel.is_cancelled());

    // Cleanup (simulate what the streaming task does)
    {
        let mut cache = engine.inner.streaming.write().unwrap();
        cache.remove(&listing_id);
    }

    // Verify it's gone
    {
        let cache = engine.inner.streaming.read().unwrap();
        assert!(!cache.contains_key(&listing_id));
    }
}

#[test]
fn test_multiple_concurrent_streaming_states() {
    use super::streaming::StreamingListingState;
    use super::testing::{TestEngine, test_listing_id};
    use std::sync::Arc;

    let engine = TestEngine::new();
    // Create multiple streaming states
    let ids = ["stream-1", "stream-2", "stream-3"];
    let states: Vec<Arc<StreamingListingState>> = ids.iter().map(|_| engine.streaming_state()).collect();

    // Insert all into cache
    {
        let mut cache = engine.inner.streaming.write().unwrap();
        for (id, state) in ids.iter().zip(states.iter()) {
            cache.insert(test_listing_id(id), Arc::clone(state));
        }
    }

    // Verify all exist
    {
        let cache = engine.inner.streaming.read().unwrap();
        assert_eq!(cache.len(), 3);
    }

    // Cancel only the second one
    engine.inner.cancel_listing(&test_listing_id("stream-2"));

    // Verify only second is cancelled
    assert!(!states[0].cancel.is_cancelled());
    assert!(states[1].cancel.is_cancelled());
    assert!(!states[2].cancel.is_cancelled());
}
