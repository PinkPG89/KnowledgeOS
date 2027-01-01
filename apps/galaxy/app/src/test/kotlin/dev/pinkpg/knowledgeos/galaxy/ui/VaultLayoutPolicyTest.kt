package dev.pinkpg.knowledgeos.galaxy.ui

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class VaultLayoutPolicyTest {
    @Test
    fun narrowPhonePortraitUsesSingleColumnCompactLayout() {
        // 1080x2400 at 420dpi (~411dp) and 360dp compact screens must not split into two cramped columns.
        assertTrue(shouldUseCompactVaultLayout(availableWidthDp = 360f, fontScale = 1.0f))
        assertTrue(shouldUseCompactVaultLayout(availableWidthDp = 411f, fontScale = 1.0f))
        assertTrue(shouldUseCompactVaultLayout(availableWidthDp = 411f, fontScale = 1.35f))
    }

    @Test
    fun enlargedFontScaleSwitchesMediumWidthToCompactLayout() {
        // Even on a 760dp medium-width window, 1.5x font scale leaves <640dp effective width.
        assertTrue(shouldUseCompactVaultLayout(availableWidthDp = 760f, fontScale = 1.5f))
        assertFalse(shouldUseCompactVaultLayout(availableWidthDp = 760f, fontScale = 1.0f))
    }

    @Test
    fun wideTabletUsesTwoPaneLayoutAtNormalFontScale() {
        assertFalse(shouldUseCompactVaultLayout(availableWidthDp = 960f, fontScale = 1.0f))
        assertFalse(shouldUseCompactVaultLayout(availableWidthDp = 1200f, fontScale = 1.3f))
    }
}
