# A character for Code Arena's PET

- `pet.json` says what the character is called and which pictures each state has.
- Each picture is an SVG (or a PNG or a WebP) on a canvas of 192 by 192, standing on line 184.
- Only `idle` is needed. The other states are `asks`, `failed`, `done`, `working`, `thinking`, `sleeping`, `greets`,
  `held`, `listening` and `speaking`; one you leave out shows another in its place.

Look at it while you draw: put this folder in the `pets` folder beside Code Arena's settings file.

    code-arena pet check .        says every fault, with the file and the line
    code-arena pet import .       shows what it holds and brings it in

To give it to someone, zip what is in this folder (not the folder itself) into a file that ends in `.capet`.
Draw what is your own: not a character that belongs to someone else.
The whole format is in docs/pets.md of Code Arena.
