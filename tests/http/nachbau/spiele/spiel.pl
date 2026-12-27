# Nachgebauter Steam-Server: beantwortet A2S mit Rückfrage, endet auf „ende“ und schreibt dabei wie viele Spiele seine
# Config aus dem Speicher zurück.
use strict; use IO::Socket::INET; use IO::Select;
$| = 1;
my %a = @ARGV;
my $file = "cfg/spiel.ini";
open(my $f, "<", $file) or die; my $config = join "", <$f>; close $f;
print "Name: $a{-name}\n", $config, "bereit\n";
my $u = IO::Socket::INET->new(LocalPort => $a{-query}, Proto => "udp") or die;
my $s = IO::Select->new($u, \*STDIN);
while (1) {
  for my $h ($s->can_read) {
    if ($h == $u) {
      $u->recv(my $q, 100);
      my $kind = substr($q, 4, 1);
      if (substr($q, -4) ne "WXYZ") { $u->send("\xff\xff\xff\xffAWXYZ"); next }
      $u->send("\xff\xff\xff\xff" . ($kind eq "T" ? "I\x11$a{-name}\0Insel\0x\0x\0\0\0\x01\x0a\0" : "D\x01\0Kim\0" . "\0" x 8));
    } else {
      sysread(STDIN, my $line, 1000) or exit 0;
      if ($line =~ /^ende$/m) { open(my $o, ">", $file); print $o $config; close $o; print "beendet\n"; exit 0 }
      print "Eingabe: $line";
    }
  }
}
