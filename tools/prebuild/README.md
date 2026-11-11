# Offline prebuild tooling

Python is used only by explicit builds, never runtime playback. The cache contract
is specified in docs/07-v2-architecture.md §7; serialized fixtures and implementation
follow staged development. No builder exists yet. Do not execute historical evidence
scripts as builds. Theme code is trusted code at explicit build time.
