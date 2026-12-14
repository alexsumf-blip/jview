# Методы, которые вызываются из Rust через JNI, нельзя переименовывать.
-keep class com.jview.app.Native { *; }
-keep interface com.jview.app.Progress { *; }
-keep class * implements com.jview.app.Progress { *; }
