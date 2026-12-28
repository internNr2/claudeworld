//! Scheduling priority of a thread.

/// Asks the system to schedule the calling thread ahead of ordinary ones: for work with a
/// deadline that the player notices (a simulation tick). A hint: returns whether the system took
/// it (always `false` where there is no such control). Never affects results.
///
/// There is no counterpart for background work on purpose: on Apple silicon the classes below the
/// default one run on the efficiency cores, which makes meshing about ten times slower.
#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
pub fn raise_thread_priority() -> bool {
    // SAFETY: only changes the scheduling class of the calling thread; no pointers involved.
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INITIATED, 0) == 0
    }
}

/// Asks the system to schedule the calling thread ahead of ordinary ones (not possible here).
#[cfg(not(target_os = "macos"))]
pub fn raise_thread_priority() -> bool {
    false
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_thread_can_raise_its_priority() {
        assert_eq!(super::raise_thread_priority(), cfg!(target_os = "macos"));
    }
}
