#!/bin/zsh
# Open a file in Microsoft Office (Mac) and save Office's own copy of it.
#
#   office.sh <file.xlsx|file.csv|file.docx> <copy.xlsx|copy.docx>
#
# Exit codes: 0 Office opened the file and saved the copy; 3 Office refused to open it (Excel declines a file
# it would have to repair); 4 timed out; 2 bad arguments; 1 other errors (message on stderr).
#
# Word repairs some damaged files silently, so a 0 here is not proof that a .docx is valid: run the Open XML
# validator too (check.py does both). Office only reads files inside its sandbox folder without asking for
# access, so the file is copied there first.
emulate -L zsh
f=$1; out=$2; ext=${f:e:l}
[[ -f $f && -n $out ]] || { echo "usage: office.sh <file> <copy>" >&2; exit 2; }
case $ext in
  xlsx|xlsm|csv) app=Excel ;;
  docx|docm) app=Word ;;
  *) echo "office.sh: unsupported file type .$ext" >&2; exit 2 ;;
esac
box=~/Library/Containers/com.microsoft.$app/Data/fetlar-writer-check
mkdir -p $box
in=$box/in.$ext; copy=$box/copy.${out:e}
rm -f $in $copy; cp "$f" $in
IN="((POSIX file \"$in\") as text)"; COPY="((POSIX file \"$copy\") as text)"
pgrep -xq "Microsoft $app" || { open -ga "Microsoft $app"; sleep 8; }

if [[ $app == Excel ]]; then
  script="tell application \"Microsoft Excel\"
  set display alerts to false
  try
    open workbook workbook file name $IN
  on error msg
    return \"REFUSED: \" & msg
  end try
  set w to active workbook
  save workbook as w filename $COPY file format Excel XML file format
  close w saving no
  return \"OK\"
end tell"
else
  script="tell application \"Microsoft Word\"
  set display alerts to alerts none
  try
    open file name $IN
  on error msg
    return \"REFUSED: \" & msg
  end try
  set d to active document
  save as d file name $COPY file format format document
  close d saving no
  return \"OK\"
end tell"
fi

res=$(timeout 120 osascript -e $script 2>&1); rc=$?
rm -f $in
if [[ $rc == 124 ]]; then
  # A dialog or a hang: quit the app so the next file starts clean.
  pkill -x "Microsoft $app"; sleep 2; pkill -9 -x "Microsoft $app" 2>/dev/null
  echo "office.sh: timed out" >&2; exit 4
fi
if [[ $res == REFUSED:* || $res == *"Parameter error"* ]]; then
  osascript -e "tell application \"Microsoft $app\" to close every ${${app:#Excel}:+document}${${app:#Word}:+workbook} saving no" >/dev/null 2>&1
  echo "office.sh: $app refused the file: ${res#REFUSED: }" >&2; exit 3
fi
if [[ $rc != 0 || $res != OK ]]; then
  echo "office.sh: $res" >&2; exit 1
fi
[[ -s $copy ]] || { echo "office.sh: $app saved no copy" >&2; exit 1; }
mv $copy "$out"
