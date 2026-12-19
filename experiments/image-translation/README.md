# NioTranslate image translation experiment

This is the separate Windows/Tauri prototype. It is not part of the native portable Windows build.

- Paste or drop an image to preview the text regions and place translations on top of the image.
- OCR runs on-device using Tesseract OCR installed in its standard Windows installation directory. Install Simplified Chinese (chi_sim) and Vietnamese (vie) language data; English (eng) can be added. Tesseract and the language data are not bundled.
- Cloud translation sends recognized text, not the image, to the provider you deliberately configure in the prototype. Images, user settings and keys are not published here.
- On Windows install the Rust MSVC toolchain, Windows SDK and WebView2. From this directory build or test with Cargo (locked dependencies); do not confuse this build with the main native app.