# Cinlum typography

macOS, iOS, iPadOS and tvOS use Apple's native system face. Linux and
Windows embed Inter through GPUI. Android reads these same resources
through Compose. No system font installation is required.

The four static fonts can be reproduced from [Inter from Google Fonts](https://github.com/google/fonts/blob/e1d6480102fed30739fead0faee463101f892c8f/ofl/inter/Inter%5Bopsz%2Cwght%5D.ttf)
at commit `e1d6480102fed30739fead0faee463101f892c8f`. The source file
`Inter[opsz,wght].ttf` has SHA-256
`29160a80ff49ddcab2c97711247e08b1fab27a484a329ce8b813d820dc559031`.

Use fontTools 4.69.1 with `instantiateVariableFont`, `opsz=14`, weights
400, 500, 600 and 700, and `updateFontNames=True`. For byte-identical
output, load with `TTFont(..., recalcTimestamp=False)` and set
`head.modified` before saving to 3879911252, 3879911260, 3879911265 and
3879911266 respectively (seconds since 1904-01-01 UTC).
The [SIL Open Font License](licenses/Inter-OFL.txt)
ships with packaged distributions that embed Inter. If you distribute a
Linux or Windows binary built directly with Cargo, follow the
[notice requirements](../../docs/BUILDING.md#desktop).

| Role | Desktop and mobile | TV | Weight |
| --- | ---: | ---: | --- |
| Page title | 24 | 44 | Bold |
| Section | 18 | 36 | Bold |
| Poster title | 13 | 26 | Semibold |
| Metadata | 11.5 | 22 | Regular |

Sizes are logical units before user scaling. Use a 28-unit page inset on
desktop and a 20-unit inset on phones. On iPad, `CinlumLayout.inset`
stays at 20 in both compact and regular widths. TV retains its own safe area.
