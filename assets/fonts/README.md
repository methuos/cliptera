# Fonts

Cliptera draws the texts of Edit and the subtitles of Convey with these
fonts, popular on reels and clips. Each is built into the program, for the
window's preview and for FFmpeg (libass), which draws them on the video.

| File | Family | For | License |
| --- | --- | --- | --- |
| Montserrat-ExtraBold.ttf | Montserrat ExtraBold | English | SIL OFL 1.1 |
| Poppins-ExtraBold.ttf | Poppins ExtraBold | English | SIL OFL 1.1 |
| TikTokSans-ExtraBold.ttf | TikTok Sans ExtraBold | English | SIL OFL 1.1 |
| BebasNeue-Regular.ttf | Bebas Neue | English | SIL OFL 1.1 |
| Anton-Regular.ttf | Anton | English | SIL OFL 1.1 |
| LuckiestGuy-Regular.ttf | Luckiest Guy | English | Apache 2.0 |
| Almarai-ExtraBold.ttf | Almarai ExtraBold | Arabic | SIL OFL 1.1 |
| Cairo-ExtraBold.ttf | Cairo ExtraBold | Arabic | SIL OFL 1.1 |
| Tajawal-ExtraBold.ttf | Tajawal ExtraBold | Arabic | SIL OFL 1.1 |
| Changa-ExtraBold.ttf | Changa ExtraBold | Arabic | SIL OFL 1.1 |
| Lalezar-Regular.ttf | Lalezar | Arabic | SIL OFL 1.1 |
| ElMessiri-Bold.ttf | El Messiri Bold | Arabic | SIL OFL 1.1 |

They come from Google Fonts (github.com/google/fonts). Each is one fixed
weight: the variable fonts (Montserrat, TikTok Sans, Cairo, Changa,
El Messiri) were instanced with fontTools at the weight above. Hinting was
removed, which video doesn't use, and each file was given a single family
name, the one above, so that libass and the window find it by the same name.
None of these fonts declares a Reserved Font Name. Their licenses are in
`licenses/`.
