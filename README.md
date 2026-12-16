Terminal based intercepting proxy written in rust with `tmux` and `vim` as user
interface.

<!-- TABLE OF CONTENTS -->
<details>
  <summary><b>Table of Contents</b></summary>
  <ol>
    <li><a href="#about-the-project">About The Project</a></li>
    <li><a href="#features">Features</a></li>
    <li><a href="#prerequisites">Prerequisites</a></li>
    <li><a href="#installation">Installation</a></li>
    <ul>
        <li><a href="#make">Make</a></li>
        <li><a href="#manual-installation">Manual Installation</a></li>
        <li><a href="#add-ca">Add CA</a></li>
    </ul>
    <li><a href="#usage">Usage</a></li>
    <ul>
        <li><a href="#options">Options</a></li>
    </ul>
    <li><a href="#windows">Windows</a></li>
    <ul>
        <li><a href="#interceptor">Interceptor</a></li>
        <li><a href="#history">History</a></li>
        <li><a href="#repeater">Repeater</a></li>
        <li><a href="#addons">Addons</a></li>
        <ul>
            <li><a href="#add-new-addons">Add new addons</a></li>
        </ul>
    </ul>
    <li><a href="#file-types">Filetypes</a></li>
        <ul>
            <li><a href="#his-http-history">his</a></li>
            <ul>
                <li><a href="#conceal">conceal</a></li>
            </ul>
            <li><a href="#req-http-request">req</a></li>
            <ul>
                <li><a href="#variables">Variables</a></li>
                <li><a href="#extended-attributes">Extended Attributes</a></li>
            </ul>
            <li><a href="#res-http-response">res</a></li>
            <li><a href="#whis-all-websocket-history">whis</a></li>
            <li><a href="#wsess-single-websocket-session-history">wsess</a></li>
            <li><a href="#wreq-websocket-request">wreq</a></li>
            <li><a href="#popup-popup-window">popup</a></li>
        </ul>
    <li><a href="#search">Search</a></li>
    <li><a href="#encoding-and-decoding">Encoding and Decoding</a></li>
    <li><a href="#configuration">Configuration</a></li>
    <ul>
        <li><a href="#tmux-config">Tmux Config</a></li>
        <li><a href="#zxc-config">Zxc Config</a></li>
        <ul>
            <li><a href="#global">Global Config</a></li>
            <li><a href="#local">Local Config</a></li>
            <ul>
                <li><a href="#edit-local-config">Edit Local Config</a></li>
            </ul>
        </ul>
        <li><a href="#vim-config">Vim Config</a></li>
    </ul>
    <li><a href="#highlight-groups">Highlight Groups</a></li>
    <li><a href="#logging">Logging</a></li>
    <li><a href="#debugging">Debugging</a></li>
    <li><a href="#roadmap">Roadmap</a></li>
    <li><a href="#contributing">Contributing</a></li>
    <li><a href="#social">Social</a></li>
  </ol>
</details>

<a id="screenshots"></a>
<details>
<summary><b>Screenshots</b></summary>
  <h3>Interceptor </h3>
  <img src="./assets/interceptor.png">
  <h3>Interceptor Showq</h3>
  <img src="./assets/interceptor_showq.png">
  <h3>History with 100k+ entries</h3>
  <img src="./assets/history.png">
  <h3>History edit host scope</h3>
  <img src="./assets/history_edit_host_scope.png">
  <h3>History edit status code scope</h3>
  <img src="./assets/history_edit_scode_scope.png">
  <h3>History edit uri scope</h3>
  <img src="./assets/history_edit_uri_scope.png">
  <h3>History show host scope</h3>
  <img src="./assets/history_show_host_scope.png">
  <h3>History show status code scope</h3>
  <img src="./assets/history_show_scode_scope.png">
  <h3>History show uri scope</h3>
  <img src="./assets/history_show_uri_scope.png">
  <h3>History show filters</h3>
  <img src="./assets/history_show_filters.png">
  <h3>History apply filters</h3>
  <img src="./assets/history_apply_filters.png">
  <h3>Repeater </h3>
  <img src="./assets/repeater.png">
  <h3>Repeater websocket</h3>
  <img src="./assets/repeater_websocket.png">
  <h3>Addons - ffuf</h3>
  <img src="./assets/addon_ffuf.png">
  <h3>Addons - sqlmap</h3>
  <img src="./assets/addon_sqlmap.png">
  <h3>Edit buffer variables</h3>
  <img src="./assets/edit_bufvar.png">
  <h3>Edit Local Config in popup</h3>
  <img src="./assets/edit_local_config.png">
  <h3>Log</h3>
  <img src="./assets/log.png">
</details>


## About The Project
The tool requires ![zxc.vim][zxc.vim] vim plugin which enables vim to function
as a user interface. Each window and filetype has its own set of keybindings
and commands.

The following windows are present in zxc:
* [Interceptor](#interceptor)
* [History](#history)
* [Repeater](#repeater)
* [Addons](#addons)

When <b>zxc</b> is called a list of bash ![alias][alias] is used to spawn vim
with specific window name which loads corresponding vim config. All windows are
vim instances which communicate with <b>zxc</b> binary via unixsocket channel.

Alias       | Window
:-----------|:---------
interceptor | Interceptor
vhistory    | History
repeater    | Repeater
addons      | Addons

The windows (except history which halts recording) can be closed and reopened
using their respective aliases.
```
                        ┌─────────────┐
       ┌───────────────►│  zxc binary │◄────┬───────────────┐
       │                └┬────────────┘     │               │
       │                 │                  │               │
       │                 │    unix socket   │               │
       │                 │                  │               │
┌──────▼──────┐   ┌──────▼──────┐   ┌───────▼─────┐   ┌─────▼──────┐
│ Interceptor │   │   History   │   │   Repeater  │   │  Addons    │
└─────────────┘   └─────────────┘   └─────────────┘   └────────────┘
```

## Features
* tmux and vim as user interface.
* Disk based storage.
* Custom http/1.1 parser to send malformed requests.
* http/1.1, http/2 and websocket support.

## Prerequisites
* getfattr (Linux) or xattr (built-in on macOS), required for request metadata in Vim
* tmux
* vim (>= 8.2.4684) with the following features
  - channel
  - popupwin
  - terminal
  - timers
  - conceal (optional, for `.his` column hiding and `g:uri_conceal`)
* ffuf (optional, used by the Addons window)
* sqlmap (optional, used by the Addons window)
* column with `-o` support (optional for indenting history files; macOS needs Homebrew `util-linux`)

If `getfattr`/`xattr` is missing, `make` warns and continues; request metadata
will not be displayed in Vim.

### Packages
Linux (Debian/Ubuntu):
```
attr tmux vim ffuf sqlmap bsdextrautils
```

macOS (Homebrew):
```
brew install tmux vim ffuf sqlmap
```

## Installation
### Requirements
* cargo msrv 1.100
* make
* openssl

#### CA certificate
```
make ca
```

### Make
```
make
make install
```
`make install` builds the release binary. Copy `target/release/zxc` into a
directory in `$PATH`, for example `$HOME/.local/bin`. If `CARGO_TARGET_DIR` is
set, copy `$CARGO_TARGET_DIR/release/zxc` instead. Install [vim
plugin](#vim-plugin).

### Manual Installation
1. Copy config files
```
mkdir -p "$HOME/.config/zxc"
cp ./config/alias ./config/config.toml ./config/tmux.conf "$HOME/.config/zxc/"
```
2. Generate private key
```
(umask 077 && openssl genpkey -algorithm RSA -pkeyopt rsa_keygen_bits:2048 \
  -out "$HOME/.config/zxc/private.key")
chmod 600 "$HOME/.config/zxc/private.key"
```
3. Generate CA certificate using ./mkscripts/CA.cnf as CA config.
```
openssl req -x509 -new -nodes -key "$HOME/.config/zxc/private.key" \
  -sha256 -days 1024 -out "$HOME/.config/zxc/zxca.crt" \
  -extensions v3_req -config ./mkscripts/CA.cnf
chmod 644 "$HOME/.config/zxc/zxca.crt"
```
4. Copy vim config
```
mkdir -p "$HOME/.vim/plugin"
cp ./config/example/zxc.vim "$HOME/.vim/plugin/zxc.vim"
```
5. Copy filetype plugins (optional)
```
mkdir -p "$HOME/.vim/ftplugin"
cp -R ./config/example/ftplugin/. "$HOME/.vim/ftplugin/"
```
6. Build zxc or download from release.
```
cargo build --release
```
Then copy `./target/release/zxc` into a directory in `$PATH`.
### vim plugin
Install [zxc.vim][zxc.vim] plugin.
```
mkdir -p $HOME/.vim/pack/git-plugins/start/
git clone --depth 1 https://github.com/hail-hydrant/zxc.vim $HOME/.vim/pack/git-plugins/start/zxc.vim
```

#### Add CA
Add CA certificate from `$HOME/.config/zxc/zxca.crt` to your trusted CA
or browser.

## Usage
```
zxc
```

### Options
```
  -n, --new-name <NEW_NAME>         Session name to create
  -a, --attach <ATTACH_NAME>        Session name to attach to
  -l, --listen <LISTEN>             Interface to bind the proxy listener to [default: 127.0.0.1]
  -p, --port <PORT>                 Proxy port to use [default: 8080]
  -i, --include <INCLUDED_DOMAINS>  List of domains to intercept
  -e, --exclude <EXCLUDED_DOMAINS>  List of domains to not intercept
      --no-ws                       Do not intercept WebSocket connections
  -d, --debug                       Debug mode
  -h, --help                        Print help
```

`-i` and `-e` are mutually exclusive. The values should be in format
`domain:port`.

For example, to intercept all domains except https://<i></i>example.com,
```
zxc -e example.com:443
```

The flags also support wildcard. For example, to intercept all sub domains of
http://*.example.com
```
zxc -i *.example.com:80
```

The domains can be comma separated list of values.
```
zxc -i example.com:80,example.com:443
```

## Windows
### Interceptor
Displays intercepted requests and responses. Each request or response is added
as buffer.

Command             | Description
:---------          | :---------
InterToggle         | Toggle Interception
InterForward        | Forward current request/response
InterForwardAll     | Forward all requests and responses in queue
InterForwardWithRes | Forward Request + Intercept Response
Showq               | Show interception queue with their respective scheme and host
DropMsg             | Drop current request/response

### History
Displays the following history files,
* http history ([his](#his-http-history))
* all websocket history ([whis](#whis-all-websocket-history)) 
* single websocket session history ([wsess](#wsess-single-websocket-session-history)) 

Performs history recording. Closing it halts recording. In case of closing the
window accidentally reopen it by calling `vhistory` to resume recording. If zxc
exits without the history window, a state file `.history.state` is created to
resume logging the next time zxc is attached to this session. 

#### Note
Window is non modifiable and read only.

### Repeater
Repeater window is used to repeat requests. The original request is copied to a
folder named `r-<n>` for http and `websocket/r-ws-<n>/scratch.wreq` for
websocket within the specific history folder, where `<n>` is the next repeater index.

Command             | Description                       | Availability
:---------          | :---------                        | :---------
RepeaterSend        | Send Request                      | `.req` and `scratch.wreq`
WsEstablish         | Establish Websocket Connection    | `.req` in ws repeater
WsBinary            | Toggle binary websocket frame     | `.wreq` and `scratch.wreq`

To repeat a websocket request,
1. In a websocket request (`wreq`) file, call `WsSendToRepeater`.
2. In repeater window, http request corresponding to the websocket handshake is
   displayed in top-left.
3. Call `WsEstablish` in the request(`req`) window to establish a websocket connection.
4. Write the data in `scratch.wreq` in bottom left and call `RepeaterSend` to
   send. Call `WsBinary` to toggle between text and binary frames.

### Addons
Addons window is used to run additional tools. The original request is copied
to `addons/$addon_prefix-$id.req` within the specific history folder, with the
prefix specific to the addon being called. . The request is displayed in the
top window and a terminal with addon cmd and arguments is displayed in bottom
split. Currently, `ffuf` and `sqlmap` are available.

#### Add New Addons
Refer to ![global config][config.toml] for example addon integration.
##### 1. Defining addon
Define a new table in `$HOME/.config/zxc/config.toml` file.<br>
`prefix` and `request_flag` are required; the other keys are optional.

Key             | Description
:---------      | :---------
prefix          | Prefix for resulting file used by the addon
request_flag    | Flag used by the addon to identify the request file<br>For example, `-r` for sqlmap and `-request` for ffuf</br>
http_flag       | Flag used by the addon to identify http scheme<br>For example, `-request-proto http` for ffuf</br>
https_flag      | Flag used by the addon to identify https scheme<br>For example, `--force-ssl` for sqlmap</br>
http2_flag      | Flag used by the addon to enable HTTP/2<br>For example, `--http2` for sqlmap and `-http2` for ffuf</br>
add_flag        | Additional flags that will be added to the end of the command

### Note
If the binary by default uses https, skip http_flag and vice versa.
`http2_flag` is appended only when the forwarded request is HTTP/2. If the
field is missing, the tool runs without an HTTP/2 flag. The copied request
keeps its original request line; edit the copy manually if the tool requires
`HTTP/1.1`. For HTTP/2 copies, a canonical `Host` header is inserted when it
is missing.

##### 2. Calling Addon
The addon can be called from request `.req` file by calling `RequestToAddon`
function

    call RequestToAddon("addon_name")

Calling from history `.his` file, by calling `HistoryToAddon` function

    call HistoryToAddon("addon_name")

##### 3. Define Addon Command
Add command or keymap via the ftplugin for `req` and `his`.

Example Command
for `.req`

    command RequestToAddon_Name :call RequestToAddon("addon_name")

For `.his`

    command HistoryToAddon_Name :call HistoryToAddon("addon_name")

Example Keymap
for `.req`

    nnoremap <silent> <Leader>q :call RequestToAddon("addon_name")

For `.his`

    nnoremap <silent> <Leader>q :call HistoryToAddon("addon_name")

## File Types
The following file types are available in zxc.

### his [http history]
Command                 | Description
:---------              | :---------
HistoryView             | View highlighted history<br>Default keybinding is `<CR>`
HistoryIndent           | Indent history
HistoryToRepeater       | Send to Repeater
HistoryToFuzz           | Send to Ffuf addon
HistoryToSql            | Send to Sqlmap addon
ApplyFilters            | Apply filters
ShowFilters             | Show filters in popup<br>Use `q` to close popup
ClearFilters            | Clear all filters
AddToHostScope          | Add host in current line to view scope
ClearHostScope          | Clear host view scope list
EditHostScope           | Edit host scope in popup<br>Supports Vim Regex<br>To match as regex add prefix `/r `
ShowHostScope           | Show host scope in popup<br>Use `q` to close popup
AddScode <scode>        | Add Command argument to status code scope<br>Use 'x' in place of wildcard<br>Example,<br>&emsp;&emsp;1xx : shows status code in range 100 - 199<br>&emsp;&emsp;21x : shows status code in range 210 - 219
ClearScode              | Clear status code scope
EditScode               | Edit status code scope in popup
ShowScode               | Show status code scope in popup<br>Use `q` to close popup
AddToVersionScope       | Add HTTP version in current line to view scope
ClearVersionScope       | Clear version view scope list
EditVersionScope        | Edit version scope in popup<br>Only numeric version strings are kept
ShowVersionScope        | Show version scope list in popup<br>Use `q` to close popup
AddToUriScope           | Add uri in current line to view scope
ClearUriScope           | Clear uri view scope list
EditUriScope            | Edit uri scope in a popup<br>Supports Vim Regex<br>To match as regex add prefix `/r `
ShowUriScope            | Show uri scope list in a popup
EditConfig              | Edit local config in popup <br>If the config is modified then reloaded automatically</br>
ReloadConfig            | Manually Reload config
ConcealUri              | Conceal URI column
ViewColumns             | Open popup to view and toggle visible columns (`id` stays visible)
ResetColumns            | Show all columns (`g:ColumnScope = []`)

### Note
- Vim fold is used to apply filters. Use `zR` to open all folds.

- The `HistoryIndent` command uses the `column` shell command and can be
  resource intensive on large files. Use sparingly.

- HostScope and UriScope support vim regex. Prefix the entry with `/r ` to
  match as regex. For example to match all subdomains of google.com, `/r
.*.google.com`

#### Conceal
When Vim has `+conceal`, `.his` sets `'conceallevel'` itself:
- **Column hiding:** Use `:ViewColumns` to view and toggle columns (`id` is
  always visible), `:ResetColumns` to show all columns, or set
  `g:ColumnScope`.
- **URI truncation:** Set `g:uri_conceal` in `.his` ftplugin to the number of
  leading URI characters kept visible (the rest of the URI is concealed).

### req [http request]
Command             | Description
:---------          | :---------
EditBufVar          | Edit buffer variables in a popup<br>available in `interceptor` and `repeater` windows only</br>
RequestToFuzz       | Send to Ffuf addon
RequestToRepeater   | Send to Repeater
RequestToSql        | Send to Sqlmap addon

#### Variables
`req` filetype has specific set of variables which can be modified to customize
request handling. `EditBufVar` command can be used to edit buffer variables in
a popup. Save and quit popup to reflect changes. The following variables are
available in `interceptor` and `repeater` windows.

Variable    | Type          | Description
:---------  | :--------     | :---------
b:host      | string        | Host to send request to, including optional port
b:scheme    | string        | http/https
b:sni       | string        | SNI to use in TLS handshake (only when b:scheme is https)
b:update    | bool          | Whether request should be updated according to RFC.
b:authority | string        | HTTP/2 `:authority` pseudo-header (HTTP/2 only)
b:h2_scheme | string        | HTTP/2 `:scheme` pseudo-header (HTTP/2 only)
b:is_h2     | number        | 1 for HTTP/2 requests, 0 otherwise (set by the backend)

For HTTP/2, `EditBufVar` shows `b:authority`, `b:h2_scheme`; `b:host`,
`b:scheme`, and `b:sni` are not shown (sending request to new host not
supported yet).

#### Extended Attributes
The following extended attributes are set to the `.req` filetype for users to
identify the destination for a request outside of zxc.

Value           | Description
:---------      | :----------
user.host       | Host to which request was sent, including optional port
user.http       | Set to "1" when scheme is http.<br>for https, ignored.
user.sni        | Set when scheme is https and host != sni
user.is_h2      | Set to "1" for HTTP/2 requests
user.authority  | HTTP/2 `:authority` pseudo-header
user.h2_scheme  | HTTP/2 `:scheme` pseudo-header

### res [http response]
Command             | Description
:---------          | :---------
OpenReq             | Open the corresponding request in a vertical split

Only variable `b:update` available.

### whis [All websocket history]
Command             | Description
:---------          | :---------
ViewWsHistory       | View highlighted ws flow.<br>Default binding is `<CR>`.</br>

### wsess [Single websocket session history]
Command             | Description
:---------          | :---------
ViewWsSessionHistory| View highlighted ws req/res in split.<br>Default binding is `<CR>`.</br>

### wreq [websocket request]
Binary Frames are indicated by 'b' in right corner of status line. The `b:is_bin`
buffer variable marks the frame as binary (`true` for binary, `false` for text).
It is set when opening binary frames and toggled with `WsBinary`.

Command             | Description
:---------          | :---------
WsSendToRepeater    | Send ws request to Repeater
WsBinary            | Toggle binary frame

Variables           | Description
:---------          | :---------
b:is_bin            | Marks frame as binary (`true` for binary, `false` for text).<br>Set when opening binary frames; toggled with `WsBinary`.

### popup [popup window]
The popup window can be customised by setting `g:popup_options` with vim's
`popup_create-arguments` option in users `zxc.vim` file.

### Additional Filetypes
FileType            | Description
:---------          | :---------
wres                | websocket response
popup               | popup window

## Search
The following commands search and fill their respective lists.
Quickfix-list   | Location-list     | Filetypes searched
:------         | :----------       | :----------
Greq            | LGreq             | `.req`
Gres            | LGres             | `.res`
Greb            | LGreb             | both `.req` and `.res`

## Encoding and Decoding
The following commands are available in `VISUAL` mode for encoding and decoding
in `interceptor` and `repeater` windows.

Command             | Description
:------             | :---------
EBase64             | Base64 encode
DBase64             | Base64 decode
EUrl                | URL encode
DUrl                | URL decode
EUrlAll             | URL encode all characters
DUrlAll             | URL decode all characters

### Note
register x is used to store the selected text.

## Configuration
### tmux config
![tmux.conf][tmux.conf] is used to set up session aliases. In addition it
sources user's tmux.conf file from
1. $HOME/.tmux.conf
2. $XDG_CONFIG_HOME/tmux/tmux.conf
3. $HOME/.config/tmux/tmux.conf

If the tmux.conf is in custom location add the location to zxc's tmux.conf file
in `$HOME/.config/zxc/tmux.conf`
```
source-file /path/to/tmux.conf
```

### zxc config
There are two types of config files, Global and per session local config. Local
config is given preference over global config.

#### Global
Global Config file is located in `$HOME/.config/zxc/config.toml`. Default
![global config][config.toml]

Keys                    | Description                               | Possible Values
:---------              | :---------                                | :---------
excluded_domains        | List of domains to be relayed             | string list
excluded_content_types  | List of content types to be relayed       | list of:<br> app, audio, font, img, msg,<br>model, multipart, txt, video
excluded_extensions     | List of extensions to be relayed          | string list
with_ws                 | Whether to proxy websocket requests       | bool (default true in shipped config)
addons                  | Addon definitions                         | table

#### Local
Per session config is created in `$session/config.toml` based on user flags.
Only if any flag is used, local config is created. Example ![local
config][local_config.toml].

Keys                | Description                           | Possible Values
:---------          | :---------                            | :---------
listen              | Interface to bind proxy listener to   | ip address (default 127.0.0.1)
port                | Proxy port to use                     | number (default 8080)
included_domains    | List of domains to proxy              | string list
excluded_domains    | List of domains to relay              | string list
no_ws               | Whether to relay websocket requests   | bool (default false)

### Note
Include and exclude lists are mutually exclusive. If both lists are present
Include list is given preference. Supports wildcard.

##### Edit Local Config
`EditConfig` command in history window will open local config file in a popup
window. On quitting the window if the file is modified the configuration will be
reloaded automatically. If the file is edited outside of history window, call
`ReloadConfig` in history window.

### Vim Config
Each window and filetype has its own set of commands. Filetypes can be
configured in their respective ftplugin. The commands are further explained in
`:h zxc.txt`.

The following global variables are available
Variables           | Description
:--------           | :----------
g:popup_options     | Options passed to vim's `popup_create-arguments`.
g:timeout           | The time to wait for a response from zxc when blocking.<br>Default 5000 ms
g:ColumnScope       | List of visible `.his` column names (`[]` = all; `id` always shown).
g:uri_conceal       | Leading URI characters kept visible in `.his`.

Example ftplugin links
Link                | For
:---------          | :---------
[zxc][example-zxc]  | interceptor, repeater, Addons, Encoding, Decoding
[his][example-his]  | `his` filetype.
[req][example-req]  | `req` filetype.

## Highlight Groups
Each filetype has its own set of highlight groups. Use `:h
zxc-highlight-groups` to list available highlight groups. A gist of available
highlight groups can be found [here][zxcolor].

FileType            | Highlight Group Help
:---------          | :---------
his                 | zxc-hl-his
req                 | zxc-hl-req
res                 | zxc-hl-res

## Logging
The log is written to `$session/log.txt`. The log can be viewed in tmux popup
using tmux command `zxcl` or `bind-key e` shortcut.

### Note
By default, tmux command-alias of index 1000 is used to store the command. In
case of conflict change the index to some unassigned value in
`$HOME/.config/zxc/tmux.conf`.

## Debugging
Run zxc with `-d` flag to enable debugging. The proxy debug info from binary is
written to `$session/log/proxy.log`. The channel log for each window is written
to `$session/log/$window_chan.log`. The windows have the following debug
commands.

Command         | Description
:---------      | :---------
PrintDebug      | Prints debug info
WriteDebug      | Writes debug info to a file named $window_debug.log in $session/log directory

## Roadmap
* Configuration based host redirection.
* Follow redirects in repeater.
* Nvim support.
* Socks support.
* http/3 support.

## Contributing
Feel free to report issues and PR's. Feature requests are most welcome.

[zxc.vim]: https://github.com/hail-hydrant/zxc.vim
[alias]: https://github.com/hail-hydrant/zxc/blob/main/config/alias
[config.toml]: https://github.com/hail-hydrant/zxc/blob/main/config/config.toml
[tmux.conf]: https://github.com/hail-hydrant/zxc/blob/main/config/tmux.conf
[local_config.toml]: https://github.com/hail-hydrant/zxc/blob/main/config/example/local_config.toml
[example-zxc]: https://github.com/hail-hydrant/zxc/blob/main/config/example/zxc.vim
[example-his]: https://github.com/hail-hydrant/zxc/blob/main/config/example/ftplugin/his.vim
[example-req]: https://github.com/hail-hydrant/zxc/blob/main/config/example/ftplugin/req.vim
[zxcolor]: https://github.com/hail-hydrant/zxc/blob/main/config/example/zxcolor.vim
