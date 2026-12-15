// Joins the last room at launch (or resumes a reconnect). Loaded last, so every script is in place before a welcome.
// A classic script sharing app.js's globals.
renderRooms(); // the join screen's rooms, drawn before .joining comes off (needs railLabel and people.js's colorOf: here every script is in)
if (sessionStorage.removed) {
  showConnectError(sessionStorage.removed);
  delete sessionStorage.removed;
  sessionStorage.left = 1;
}
if (document.documentElement.classList.contains('switching')) roomShell(storedJson('retry', {}, sessionStorage).address); // a room switch (theme.js)
// Launch straight into the last room (saved, so its password worked) through the retry path: a server that's down is
// retried, a rejection shows the join screen. Not after you left (Leave, Cancel, removed) until this app/tab closes.
// only named rooms: a friend's hosted IP is often off, and would sit retrying every launch
function launch() {
  if (invite) {
    // an invite link (app.js takeInvite): its room, joined at once under your saved name, else filled in
    delete sessionStorage.left;
    delete sessionStorage.invite;
    $('address').value = invite.address;
    $('password').value = invite.password;
    if (localStorage.name)
      sessionStorage.retry = JSON.stringify({ ...invite, n: 0, switch: true }); // refused: the join screen, as a switch
    else {
      delete sessionStorage.retry;
      $('invite-app').hidden = phoneLayout.matches;
    } // the desktop app is for computers
  }
  const last = !sessionStorage.left && localStorage.name && isRoom(localStorage.address ?? '') && savedRoom(localStorage.address ?? '');
  const resume = storedJson('retry', null, sessionStorage) ?? (last && { address: last.address, password: last.password, n: 0 });
  const inv = resume?.inv ? resume : invite?.inv && invite; // an invite link's code (#545), kept for that room's join
  if (inv) state.inv = { address: inv.address, code: inv.inv };
  $('connect').classList.toggle('joining', !!resume);
  if (resume) {
    sessionStorage.retry = JSON.stringify(resume);
    $('password').value = resume.password;
    connect(resume.address);
  }
}
// signed in (account.js): the account's settings first (≤ 5 s; a reload if any changed); a guest starts at once, as always
// (and back from Discord on the web: account.js discordReturn)
if (localStorage.account || discordBack !== null) accountReady.then((reloading) => reloading || launch());
else launch();
