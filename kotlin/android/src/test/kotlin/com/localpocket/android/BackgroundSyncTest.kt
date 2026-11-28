package com.localpocket.android

import com.localpocket.android.platform.BackgroundSync
import org.junit.Assert.assertFalse
import org.junit.Test

class BackgroundSyncTest {
    @Test fun finishSyncWorkIsNotExpedited() {
        // Expected: the "finish sync" job is ordinary work, so it never needs a foreground service
        // (no FOREGROUND_SERVICE_DATA_SYNC declaration on Google Play).
        assertFalse(BackgroundSync.finishRequest().workSpec.expedited)
    }
}
