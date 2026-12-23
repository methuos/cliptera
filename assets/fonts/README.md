# Fonts

Cliptera draws the texts of Edit and the subtitles of Cuts & Subtitles
with these fonts, popular on reels and clips. Each is built into the program, for the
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
| ArefRuqaa-Bold.ttf | Aref Ruqaa Bold | Arabic | SIL OFL 1.1 |
| Amiri-Bold.ttf | Amiri Bold | Arabic | SIL OFL 1.1 |
| ReemKufi-Bold.ttf | Reem Kufi Bold | Arabic | SIL OFL 1.1 |
| Lemonada-Bold.ttf | Lemonada Bold | Arabic | SIL OFL 1.1 |
| BalooBhaijaan2-ExtraBold.ttf | Baloo Bhaijaan 2 ExtraBold | Arabic | SIL OFL 1.1 |
| Rakkas-Regular.ttf | Rakkas | Arabic | SIL OFL 1.1 |

They come from Google Fonts (github.com/google/fonts). Each is one fixed
weight: the variable fonts (Montserrat, TikTok Sans, Cairo, Changa,
El Messiri, Reem Kufi, Lemonada, Baloo Bhaijaan 2) were instanced with
fontTools at the weight above. Hinting was
removed, which video doesn't use, and each file was given a single family
name, the one above, so that libass and the window find it by the same name.
Two declare a Reserved Font Name, neither of which is used here: Aref
Ruqaa reserves "EURM10", Reem Kufi "Josefin Sans". The others declare none.
Their licenses are in `licenses/`.
