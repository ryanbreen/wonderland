# jq cases

The reference is jq 1.7.1 of Debian 13. bcapture recorded every case from it but `help`
and `says-option`, whose words are ours.

The fixture `shop` holds the files that the cases read: orders, a list of servers, a log, two
settings files, and a table. `language` holds a program for each part of the language, and
`modules` a folder of modules and a `.jq` in the home directory.

| Cases | What they hold |
| --- | --- |
| `pretty` to `nul-inside`, `records-out` | The forms of output, and colors |
| `records-in`, `lines` to `numbers` | The forms of input, and numbers that keep their digits |
| `broken-value` to `too-deep` | JSON that is broken, cut off, no UTF-8, or too deep, with its place |
| `variables` to `halts-json` | Arguments, a program in a file, and the exit statuses |
| `says-*` | Errors in a program, and in what it is given |
| `modules`, `home-file`, `messages`, `environment` | What a program finds around it |
| `order`, `functions`, `loops`, `patterns`, `errors`, `assign`, `paths` | The language |
| `text`, `formats`, `lists`, `regex`, `longest`, `classes`, `dates`, `math`, `special`, `tables` | The functions |
| `each-step`, `arguments`, `reduce-path`, `slices-gone` | What is evaluated first, and what is left after an error or a deletion |
| `places`, `raw-records`, `cut-record`, `cut-record-told`, `halts-after-missing` | Places in the input, records, and the status after a missing file |
| `close-numbers`, `long-numbers`, `ragged`, `group-names`, `group-twice`, `weeks`, `far-dates`, `nul-formats` | Numbers and names at the edges of the functions |
| `report-csv`, `servers`, `log`, `merge`, `leaves` | What people do with it |

jq does some things in another way than the reference, on purpose. They are under NOTES in
[jq(1)](../../../docs/commands/jq.md). No golden holds one of them.
