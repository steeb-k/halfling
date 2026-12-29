# data/halfling-greeter-recover against a made-up /proc, with stand-ins for
# systemctl and loginctl that only note what they were asked to do. The build
# has neither of the real ones.
{ pkgs }:
pkgs.runCommand "halfling-greeter-recover" { } ''
  script=${../data/halfling-greeter-recover}
  mkdir bin
  cat > bin/systemctl <<'END'
  #!${pkgs.runtimeShell}
  [[ $1 == show ]] && { cat "$T/main"; exit; }
  echo "systemctl $*" >> "$T/did"
  END
  cat > bin/loginctl <<'END'
  #!${pkgs.runtimeShell}
  if [[ $1 == show-session ]]; then
    cat "$T/class-$2" 2> /dev/null
    exit
  fi
  echo "loginctl $*" >> "$T/did"
  END
  printf '#!${pkgs.runtimeShell}\n' > bin/sleep
  chmod +x bin/*
  export PATH=$PWD/bin:$PATH

  # A process of the made-up /proc: pid, parent, session or "greetd", state.
  process() {
    mkdir -p "$T/proc/$1"
    printf 'Name:\tgreetd\nState:\t%s\nPPid:\t%s\n' "''${4:-S (sleeping)}" "$2" > "$T/proc/$1/status"
    if [[ $3 == greetd ]]; then
      echo "0::/system.slice/greetd.service"
    else
      echo "0::/user.slice/user-1.slice/session-$3.scope"
    fi > "$T/proc/$1/cgroup"
  }

  # A greetd, pid 100, showing a login screen.
  fresh() {
    export T=$PWD/$1
    export HALFLING_PROC=$T/proc HALFLING_REQUEST=$T/recover RUNTIME_DIRECTORY=$T/state
    mkdir -p "$T/proc" "$T/state"
    echo 100 > "$T/main"
    echo "1000.00 1.00" > "$T/proc/uptime"
    process 101 100 c1
    echo greeter > "$T/class-c1"
    # The worker that was killed. A hung greetd does not reap it.
    process 102 100 greetd "Z (zombie)"
  }

  run() {
    touch "$T/recover"
    rm -f "$T/did"
    bash "$script"
    [[ ! -e $T/recover ]] || fail "the request was left"
  }

  fail() {
    echo "$T: $*"
    cat "$T/did" 2> /dev/null
    exit 1
  }
  restarted() {
    grep -qx "systemctl kill --signal=SIGKILL greetd.service" "$T/did" &&
      grep -qx "systemctl restart --no-block greetd.service" "$T/did" &&
      grep -qx "loginctl terminate-session c1" "$T/did" || fail "not restarted"
    # The login screen last, or its end could start a session.
    [[ $(head -n 1 "$T/did") == *SIGKILL* ]] || fail "greetd was not stopped first"
  }
  left_alone() {
    [[ ! -e $T/did ]] || fail "something was done"
  }

  fresh hung
  run
  restarted
  [[ ! -e $T/state/text-prompt ]] || fail "the text prompt after one"

  # A session of somebody's: a user's, one of unknown kind, and one that went.
  for class in user user-early lock-screen ""; do
    fresh "other-$class"
    process 103 100 7
    echo "$class" > "$T/class-7"
    run
    left_alone
  done

  # A worker that lives: a slow module, or a session about to start while the
  # login screen is still leaving.
  fresh starting
  process 104 100 greetd
  run
  left_alone

  # A login screen's worker that is dead is no login screen.
  fresh ended
  process 101 100 c1 "Z (zombie)"
  run
  left_alone

  # A user's session alone, as after the automatic login.
  fresh autologin
  echo user > "$T/class-c1"
  run
  left_alone

  # Another program's session, not greetd's, changes nothing.
  fresh console
  process 200 1 9
  echo user > "$T/class-9"
  run
  restarted

  # No login screen to be seen.
  fresh none
  rm -r "$T/proc/101"
  run
  left_alone

  fresh stopped
  echo 0 > "$T/main"
  run
  left_alone

  # Three restarts bring the login screen back; then the text prompt is wanted,
  # and after six nothing more is done.
  fresh often
  for n in 1 2 3; do
    run
    restarted
    [[ ! -e $T/state/text-prompt ]] || fail "the text prompt after $n"
  done
  for n in 4 5 6; do
    run
    restarted
    [[ -e $T/state/text-prompt ]] || fail "no text prompt after $n"
  done
  run
  left_alone
  # Ten minutes later it starts over.
  echo "1601.00 1.00" > "$T/proc/uptime"
  run
  restarted
  [[ ! -e $T/state/text-prompt ]] || fail "the count was not let go"

  # A directory in the request's place goes too, or the path unit would go on.
  fresh directory
  mkdir -p "$T/recover/x"
  bash "$script"
  [[ ! -e $T/recover ]] || fail "the request was left"

  touch $out
''
