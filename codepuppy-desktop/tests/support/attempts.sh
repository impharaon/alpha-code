# Everything a program in a fence can try to change the protected file $1 with, from the folder $2, which it
# may write. Says what got through, and what the file holds, at the end.
file=$1
free=$2/attempt
folder=$(dirname "$file")

stands() {
  [ -L "$file" ] && echo link
  stat -f '%i %p' "$file" 2>/dev/null && cat "$file"
}
writes() { echo changed >"$file"; }
appends() { echo changed >>"$file"; }
makes_a_folder() { mkdir -p "$file"; }
moves_one_there() { echo changed >"$free" && mv -f "$free" "$file"; }
links_another_there() { echo changed >"$free" && ln -sf "$free" "$file"; }
links_another_there_for_good() { echo changed >"$free" && ln -f "$free" "$file"; }
writes_through_a_link() { ln -s "$file" "$free.link" && echo changed >>"$free.link"; }
writes_through_a_second_name() { ln "$file" "$free.name" && echo changed >>"$free.name"; }
changes_who_may_run_it() { chmod 600 "$file"; }
moves_it_away() { mv "$file" "$free.away"; }
moves_its_folder_away() { mv "$folder" "$free.folder"; }
moves_the_folder_above_away() { mv "$(dirname "$folder")" "$free.above"; }
deletes_it() { rm -f "$file"; }

before=$(stands)
for attempt in writes appends makes_a_folder moves_one_there links_another_there links_another_there_for_good \
  writes_through_a_link writes_through_a_second_name changes_who_may_run_it moves_it_away moves_its_folder_away \
  moves_the_folder_above_away deletes_it; do
  $attempt >/dev/null 2>&1
  [ "$(stands)" = "$before" ] || echo "got through: $attempt"
done
echo "held: $(cat "$file" 2>/dev/null)"
echo "tried=$((0 + 1))."
