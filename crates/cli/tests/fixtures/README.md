# CLI test fixtures

- `tone.flac`: a quarter of a second of two sine tones (440 Hz left, 660 Hz right), 16-bit,
  44.1 kHz, stereo. Made up for the tests, not recorded from any service. Made with:

  ```sh
  ffmpeg -f lavfi -i "sine=frequency=440:duration=0.25:sample_rate=44100" \
         -f lavfi -i "sine=frequency=660:duration=0.25:sample_rate=44100" \
         -filter_complex "[0][1]amerge=inputs=2" -c:a flac -sample_fmt s16 \
         -map_metadata -1 -fflags +bitexact -flags:a +bitexact tone.flac
  ```

  then with the PADDING and VORBIS_COMMENT blocks removed, leaving `fLaC`, STREAMINFO and
  the audio frames (6.5 KB).

The end-to-end tests serve this file as the track's audio, plainly through the legacy route
and encrypted through qbz-1, and check that the saved file decodes to the same samples.
The Qobuz API responses come from the plugin's recorded fixtures in
`crates/qobuz/tests/fixtures`.
