# Heads of the org chart

One head per seat, as text (`docs/org.md`, "Looks"): `<look>.txt`, and `<look>-b.txt` for the second
frame of its animation.

```
# #1e1e1e
o #d97757

....####....
...#oooo#...
```

A palette (`<char> #rrggbb`, one per line), a blank line, then the rows: one character per pixel, `.`
clear. 32 wide, 32 to 40 high. The app lowers a head by its blank rows at the bottom, so it stands on
the floor of its box, which is 22 cells high: whatever is higher pokes out, and a head with 25 or more
drawn rows does so clearly (the test asks for 3 cells at least).
`build.rs` embeds every `.txt` in this folder, so a new file only needs a build. A look with no file, or
one that does not read, is drawn as the robot in `src/org/head.rs`, in the seat's colour;
`cargo test --lib org::head` says which files do not read, and why.
