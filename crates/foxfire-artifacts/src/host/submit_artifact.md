Show the user something you made, inline in the conversation.

Submit one or more files together: `{"artifacts":[{"url":"/work/editorial.html","title":"Editorial"},{"url":"/work/compact.html","title":"Compact"}]}`. One file appears inline; multiple files appear on one comparison board in the order supplied.

For many variations, write one shared template and a short local generator. Loop over the variations and write one complete page per stable filename; submit the generated files together rather than repeating the shared HTML in your tool calls. For example: `for (const v of variants) writeFileSync(v.slug + ".html", renderPage(v))`. Submit the outputs, not the template or generator.

Write each artifact to a file first. It is shown where the user is, which may be a different machine from yours, so it must stand alone: an HTML page must inline its styles, scripts and images, and not refer to other local files.

The file is read and copied when you submit it. To show a change, edit the file and submit it again: the next version takes the place of the one the user was shown, and the user can still look back at earlier ones.

To revise one variation, resubmit just its file. The others stay in place. To append variations, submit the new files alongside any existing member. Files from different boards cannot be merged. The receipt lists versions in submission order.

The user can comment on what you show. Their message then carries each comment as a resource starting "Comment N on the artifact …", saying which element, text, point or region of which version it is about. When you resubmit, answer every comment you were given in `replies`, by number:

- `addressed` when you made the change it asks for. Say briefly what you did in `note`.
- `question` when the user has to decide or answer something first. Ask in `note`.

You may resubmit an unchanged file just to reply. The result lists the comments still waiting for an answer. Give elements you expect to be commented on stable `id`s, so comments keep pointing at them from one version to the next.
