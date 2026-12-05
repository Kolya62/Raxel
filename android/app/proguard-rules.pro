# Methods called from Rust through JNI.
-keep class app.raxel.MainActivity { *; }
-keep class com.google.androidgamesdk.** { *; }
-keep class app.raxel.AdbShell { *; }
# libadb / Conscrypt / BouncyCastle use reflection and optional classes.
-keep class io.github.muntashirakon.adb.** { *; }
-keep class org.conscrypt.** { *; }
-dontwarn org.conscrypt.**
-dontwarn org.bouncycastle.**
-dontwarn com.android.org.conscrypt.**
-dontwarn org.apache.harmony.xnet.provider.jsse.**
