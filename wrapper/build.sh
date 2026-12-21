#!/bin/sh

cd "$(dirname "$0")"
rm -f life/unlucky/launcher/LaunchWrapper.class

# Target Java 8 bytecode so the wrapper runs on every Minecraft Java version.
javac --release 8 life/unlucky/launcher/LaunchWrapper.java
jar cvfm LaunchWrapper.jar manifest.txt life/unlucky/launcher/LaunchWrapper.class
