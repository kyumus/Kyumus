@file:OptIn(ExperimentalSharedTransitionApi::class)

package io.github.kyumus.ui

import androidx.compose.animation.AnimatedVisibilityScope
import androidx.compose.animation.ExperimentalSharedTransitionApi
import androidx.compose.animation.SharedTransitionScope
import androidx.compose.runtime.Composable
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Modifier

/** The scope covers move in between screens; set once at the root. */
val LocalSharedScope = staticCompositionLocalOf<SharedTransitionScope?> { null }

/** The screen being shown or hidden around a cover, when it animates. */
val LocalVisibilityScope = compositionLocalOf<AnimatedVisibilityScope?> { null }

/**
 * Makes this cover one object with every other cover of the same [key]:
 * when one screen gives way to another, the cover moves and grows between
 * them instead of disappearing and reappearing. Does nothing where screens
 * don't animate (the tablet's side-by-side panes).
 */
@Composable
fun Modifier.sharedCover(key: String, enabled: Boolean = true): Modifier {
    val shared = LocalSharedScope.current
    val visibility = LocalVisibilityScope.current
    if (!enabled || shared == null || visibility == null) return this
    return with(shared) {
        this@sharedCover.sharedElement(
            rememberSharedContentState(key),
            visibility,
            clipInOverlayDuringTransition = OverlayClip(CoverShape),
        )
    }
}
