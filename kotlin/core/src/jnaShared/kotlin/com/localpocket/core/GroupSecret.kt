package com.localpocket.core

import java.security.SecureRandom

/** The group password the core still needs internally. Nobody types or sees it: devices join only by invitation or "Ask to join". */
object GroupSecret {
    private const val CHARS = "abcdefghijkmnopqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789"
    private val rng = SecureRandom()

    /** 32 random characters (about 190 bits), like the Apple apps. */
    fun random(next: (Int) -> Int = { rng.nextInt(it) }): String = buildString { repeat(32) { append(CHARS[next(CHARS.length)]) } }
}
