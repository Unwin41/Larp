Larp — an x86_64 operating system written in Rust
=================================================

This directory (/home/larp) is kept in memory: changes are lost when you
restart. For permanent files write to a mounted disk (e.g. /mnt/sda1).

Some commands (many have Turkish names; `help` lists them all):
  ls -l, cat, less, edit       files
  cp, mv, rm -r, mkdir -p      file management
  grep -n pattern file         search (regular expressions)
  ps, top, kill, free, df      system
  lsblk, lspci, dmesg          hardware
  ifconfig, ping, host         network (the address comes from DHCP)
  fetch https://address/path   download over HTTP/HTTPS (-o file)
  nc, httpd, netstat           TCP: connect, file server, connection list
  play file.wav, beep, volume  sound (Intel HDA)
  larpfetch, date, calc        other
  yardim COMMAND               manual page of a command
  masa                         back to the desktop from the text console
  doom                         DOOM (manual: yardim doom)
  shutdown, reboot             power

Shell: a | b, a > file, a >> file, a 2>&1, a && b, a || b, a &
Variables: NAME=value and $NAME. Example script: lsh ornek.sh

Sound examples:
  play /usr/share/sounds/acilis.wav
  beep -f 440 -l 200 -r 3      three 440 Hz beeps
  volume 60                    volume (panel icon on the desktop: wheel/click)

Network examples:
  ping 10.0.2.2                ping the gateway (QEMU)
  httpd -p 8080 /home/larp &   serve this directory over the web
  fetch http://127.0.0.1:8080/README.txt
  nc -l 9000 &   then   echo hello | nc 127.0.0.1 9000

Desktop (masa) shortcuts:
  Ctrl+Alt+T          new terminal
  Alt+Tab             switch between windows
  Alt+F4              close the window
  Super (Windows)     start menu
  Ctrl+Alt+Backspace  log out (back to the text console)
  Shift+PgUp/PgDn     scroll back in the terminal (or use the mouse wheel)
Drag windows by the title bar and resize them from edges and corners;
double-click the title bar to maximize.

To change the language: Settings > Language and Keyboard.
Dili değiştirmek için: Settings > Language and Keyboard.
