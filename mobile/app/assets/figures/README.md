# The managers' heads

One picture per seat `look` (`<look>.png`: what the box says the seat looks like, mostly
`<person id>-<seat key>`, but not always: Desk's seat `opus` is `desk-neon`), made from the text
heads the desktop draws: `desktop/assets/org/<look>.txt` (palette, blank line, one character per pixel). 32 pixels
wide, blank rows cut off, no smoothing. A look with no picture here is drawn as a plain head in the
seat's own colour (`lib/ui/home/figure.dart`).

When a head changes or a new one comes, make its picture again from the text file, and list
it with its number of rows in `drawnFigures` (`lib/ui/home/figure.dart`; `test/figure_test.dart`
holds that list to the files).
