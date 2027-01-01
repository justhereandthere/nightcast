# All commands

`nightcast COMMAND --help` says more about each. They run with `sudo -E`, and with `VIRTAX_API`
and `VIRTAX_API_KEY` set as for virtax's own `vx`.

## A forecast

```sh
sudo -E nightcast forecast my-server
```

It finds the port by itself, and the access log that its programs have open, with the parts of
it that were put away each night. If it does not, or if you want more:

| | |
| --- | --- |
| `--log /var/log/app/access.log` | where the log is, in the common or combined format; `-` for what the command writes |
| `--port 8080`, `--check /health` | where visitors come in, and the page that says it is up |
| `--try 'systemctl restart worker'` | a remedy of yours, run in copies only |
| `--for 6h`, `--nights 48` | how far to look, and how many nights to live |
| `--tell https://hooks.slack.com/…` | posts the forecast to Slack, Discord or anything that takes JSON |
| `--above 20` | posts only from this chance on, and ends with status 2 |

## Every evening

At six, and only when there is something to worry about:

```cron
0 18 * * *  root  set -a; . /etc/nightcast.env; nightcast forecast my-server --above 20 --tell "$HOOK"
```

## Afterwards

| | |
| --- | --- |
| `nightcast visit shop 12` | walks into night 12, a minute before it goes down |
| `nightcast apply shop 1` | does what helped to the real server; asks first |
| `nightcast check shop` | has a copy live all that the real one has lived since, and compares them |
| `nightcast show`, `list` | forecasts that were made |
| `nightcast clear` | removes the captures that are kept for visits |
| `nightcast serve --public` | a page for everybody: guests may look, and have some nights lived once more on copies, 20 times an hour. They cannot start, change or stop anything |

## A demo

| | |
| --- | --- |
| `nightcast doctor` | whether all is there |
| `nightcast demo` | opens the shop, in a time zone where it is evening by now; `--zone Africa/Lagos` for another |
| `nightcast demo till --fault certificate` | opens the cash register |
| `nightcast town shop` | lets its visitors come, for as long as this runs |
