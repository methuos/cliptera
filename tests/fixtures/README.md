# Test media fixtures

Tiny files generated locally with FFmpeg's built-in sources. Nothing here was
downloaded. To regenerate them:

```sh
ffmpeg -f lavfi -i "testsrc2=size=160x90:rate=25" -f lavfi -i "sine=frequency=440:sample_rate=48000" \
  -t 1 -c:v libx264 -preset veryslow -crf 40 -pix_fmt yuv420p -c:a aac -b:a 32k -ac 2 -shortest video_audio.mp4
ffmpeg -f lavfi -i "testsrc2=size=64x36:rate=30000/1001" -t 1 -c:v libx264 -crf 45 -pix_fmt yuv420p video_only.mkv
ffmpeg -f lavfi -i "sine=frequency=220:sample_rate=44100" -t 1 -c:a libmp3lame -b:a 32k -ac 1 audio_only.mp3
printf 'this is not a video file\n' > not_media.mp4
```

| File | Contents |
| --- | --- |
| `video_audio.mp4` | 1 s, H.264 160×90 @ 25 fps (yuv420p) + AAC 48 kHz stereo |
| `video_only.mkv` | 1 s, H.264 64×36 @ 30000/1001 fps, no audio |
| `audio_only.mp3` | 1 s, MP3 44.1 kHz mono, no video |
| `not_media.mp4` | plain text with a video extension |
