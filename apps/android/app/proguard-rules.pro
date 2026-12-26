# UniFFI bindings reach Rust through JNA, which looks classes up reflectively.
-keep class com.sun.jna.** { *; }
-keep class * implements com.sun.jna.** { *; }
-keep class dev.halterio.android.link.ffi.** { *; }
-dontwarn java.awt.**
