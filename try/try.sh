#!/bin/bash
# Runs the app on a virtual screen, bare and then with a window manager, and reports.
cd "$(dirname "$0")"; app="./$1"; mkdir -p shots; chmod +x "$app"
"$app" --appimage-extract > /dev/null; bin=$PWD/nook-sym; chmod +x $bin
note() { echo "::notice title=$1::$(tr '\n' '|' | tail -c 3500)"; }
export DISPLAY=:77 NOOK_LOG=info
start() { rm -rf data; mkdir data; NOOK_DATA_DIR=$PWD/data "$@" "$bin" > said.txt 2>&1 & pid=$!; }
Xvfb :77 -noreset -screen 0 1400x900x24 > /dev/null 2>&1 & sleep 2
xsetroot -solid '#306040'
{ vulkaninfo --summary 2>&1 | grep -iE "deviceName|deviceType|driverName|error" ; xrandr --verbose | head -12; } | note system
start env; sleep 6; import -window root shots/bare-06.png; sleep 15; import -window root shots/bare-21.png
report() { { echo "alive: $(kill -0 $pid 2>&1 && echo yes || echo no)"; ps -o pid,stat,pcpu,args -p $pid; head -c 2500 said.txt; } | note $1-said
  grep -E "WARN|ERROR" data/nook.log | grep -v "VK_\|objects:\|Loader" | cut -c1-330 | tail -n 14 | note $1-log; }
report bare
{ for i in 1 2 3; do sudo gdb -p $pid -batch -ex "thread 1" -ex "bt 16" 2>/dev/null | grep -E "^#" | cut -c1-140; echo --; sleep 1; done; } | note stack
w=$(xdotool search --name '^Nook$' | tail -1); { xwininfo -id $w; xdotool search --name '^Nook$'; } 2>&1 | note window
import -window $w shots/win.png
fc-list | wc -l | note fonts
kill $pid; sleep 1
vkcube > cube-said.txt 2>&1 & c=$!; sleep 4; cw=$(xdotool search --name -i cube | tail -1); import -window root shots/cube.png; head -c 800 cube-said.txt | note cube-said; kill $c
openbox & sleep 1; picom --backend xrender & sleep 2
start env; sleep 12; import -window root shots/desk.png
w=$(xdotool search --onlyvisible --name '^Nook$' | tail -1)
{ echo "start: $(xdotool getwindowgeometry $w | tr '\n' ' ')"
  eval $(xdotool getwindowgeometry --shell $w)
  xdotool mousemove $((X+300)) $((Y+12)) mousedown 1; for i in 1 2 3 4 5 6; do xdotool mousemove_relative 10 8; sleep 0.1; done; xdotool mouseup 1; sleep 1
  echo "dragged: $(xdotool getwindowgeometry $w | tr '\n' ' ')"
  eval $(xdotool getwindowgeometry --shell $w)
  xdotool mousemove $((X+2)) $((Y+400)) mousedown 1; for i in 1 2 3 4 5 6; do xdotool mousemove_relative 15 0; sleep 0.1; done; xdotool mouseup 1; sleep 1
  echo "left edge: $(xdotool getwindowgeometry $w | tr '\n' ' ')"
  import -window root shots/desk-after.png
  eval $(xdotool getwindowgeometry --shell $w)
  xdotool mousemove $((X+300)) $((Y+12)) click --repeat 2 --delay 80 1; sleep 2
  echo "double click: $(xdotool getwindowgeometry $w | tr '\n' ' ')"; import -window root shots/desk-max.png
  } 2>&1 | note desk
report desk
kill $pid
