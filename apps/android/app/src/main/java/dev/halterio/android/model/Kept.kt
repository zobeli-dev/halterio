package dev.halterio.android.model

/**
 * A value made from state others read too, kept until what it was made from is replaced
 * (compared by instance). Main thread only.
 *
 * Not a `derivedStateOf`: derived states that share another one crash Compose ("Reading a
 * state that was created after the snapshot was taken"). It looks each one up again in the
 * snapshot it started with, and working the shared one out for the first replaces the record
 * the next would read. Reading this instead reads the state itself.
 */
class Kept<T : Any>(private val from: () -> List<Any>, private val make: () -> T) {
    private var inputs: List<Any> = emptyList()
    private var kept: T? = null

    val value: T
        get() {
            val now = from()
            kept?.let { kept -> if (now.indices.all { now[it] === inputs[it] }) return kept }
            return make().also {
                inputs = now
                kept = it
            }
        }
}
