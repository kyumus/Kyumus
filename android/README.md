# Kyumus for Android

In progress for Kyumus 2.0. The plan is in `docs/v2-plan.md` and the design in `docs/android-design.md`.

## Building

Needs the Android SDK (platform 37.2, build tools 37.0.0, NDK 30.0.16248370), a Rust toolchain with the `aarch64-linux-android` and `x86_64-linux-android` targets, and `cargo-ndk`. Gradle builds `kyumus-ffi` and its Kotlin bindings itself.

```sh
cd android
./gradlew assembleDebug     # app/build/outputs/apk/debug/app-debug.apk
```

## Signed release builds

The signing key stays out of the repository. A release build signs only when these are set, and is otherwise left unsigned:

| Variable | Value |
|---|---|
| `KYUMUS_KEYSTORE` | Path to the keystore (`.jks`) |
| `KYUMUS_KEYSTORE_PASSWORD` | The keystore's password |
| `KYUMUS_KEY_ALIAS` | The key's alias |
| `KYUMUS_KEY_PASSWORD` | The key's password |

```sh
./gradlew assembleRelease   # app/build/outputs/apk/release/app-release.apk
```

CI builds a signed release APK when the repository has the secrets `KYUMUS_KEYSTORE_BASE64` (the keystore, base64-encoded), `KYUMUS_KEYSTORE_PASSWORD`, `KYUMUS_KEY_ALIAS` and `KYUMUS_KEY_PASSWORD`.

Every update must be signed with the same key, so keep a backup of the keystore and its passwords: Android refuses an update signed by a different key, and the only way round it is to uninstall the app.
