# Kyumus's release shrinking (R8).

# UniFFI's Kotlin bindings reach the Rust library through JNA, which finds
# classes, fields and methods by name: keep JNA and the bindings whole.
-keep class com.sun.jna.** { *; }
-keep class * extends com.sun.jna.** { *; }
-keep class * implements com.sun.jna.** { *; }
-keep class uniffi.** { *; }
-dontwarn java.awt.**
-dontwarn com.sun.jna.**
