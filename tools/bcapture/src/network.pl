# Runs the cases of one fixture in a container whose private network its
# script sets up. network.rs passes how the cases run, the program's name, the
# reference's path, and the number of cases, and reads the results from
# /capture.
use strict;
use warnings;

my ($mode, $name, $reference, $cases) = @ARGV;
my $script = $mode eq 'look' ? 'network.sh' : 'change.sh';
$ENV{PATH} = '/usr/sbin:/usr/bin:/bin';
system('/bin/cp', '-a', '/capture/fixture/.', '/work/') == 0 or die "copy fixture\n";
chdir '/work' or die "work: $!\n";
# The kernel tells the name of the program that changed the rules of nft(8).
my $own = "/tmp/$name";
symlink '/ours', $own or die "$own: $!\n";
system('/bin/sh', '-e', $script) == 0 or die "$script failed\n";

sub slurp {
    my ($path) = @_;
    open my $file, '<', $path or return '';
    local $/;
    return scalar(<$file>) // '';
}

sub spill {
    my ($path, $data) = @_;
    open my $file, '>', $path or die "$path: $!\n";
    print $file $data;
    close $file or die "$path: $!\n";
}

# One run of a case, with its two streams and its status left beside its
# arguments.
sub run {
    my ($dir, $label, $program) = @_;
    my $record = "$dir/kernel";
    unlink $record if $label eq 'ours';
    my $pid = fork // die "fork: $!\n";
    if (!$pid) {
        my $input = -e "$dir/stdin" ? "$dir/stdin" : '/dev/null';
        open STDIN, '<', $input or die "stdin: $!";
        open STDOUT, '>', "$dir/$label.out" or die "stdout: $!";
        open STDERR, '>', "$dir/$label.err" or die "stderr: $!";
        my @argv = map { s/\0\z//r } slurp("$dir/argv") =~ /[^\0]*\0/g;
        %ENV = map { split /=/, $_, 2 } split /\0/, slurp("$dir/env");
        $ENV{BCAPTURE_RECORD} = $record if $label eq 'ours';
        alarm 10;
        exec { $program } $name, @argv or die "exec: $!";
    }
    waitpid $pid, 0;
    spill("$dir/$label.status", $? & 127 ? 'signal:' . ($? & 127) : $? >> 8);
    return slurp("$dir/$label.out") . "\0" . slurp("$dir/$label.err");
}

if ($mode eq 'look') {
    for my $dir (map { "/capture/$_" } 0 .. $cases - 1) {
        # An age can pass a second between the runs: try again.
        for (1 .. 5) {
            my $first = run($dir, 'reference', $reference);
            my $ours = run($dir, 'ours', $own);
            last if $first eq run($dir, 'again', $reference) && $first eq $ours;
        }
    }
    # The tables that the fixture lists, and the processes that hold sockets.
    for my $table (grep { -f } glob '/capture/fixture/proc/net/{*,*/*}') {
        my ($name) = $table =~ m{/proc/net/(.+)\z};
        spill('/capture/tables/' . $name =~ s{/}{-}r, slurp("/proc/net/$name"));
    }
    my $holders = '';
    for my $pid (sort { $a <=> $b } map { m{(\d+)\z} } glob '/proc/[0-9]*') {
        my @sockets;
        for my $file (glob "/proc/$pid/fd/*") {
            my ($inode) = (readlink($file) // '') =~ /^socket:\[(\d+)\]/ or next;
            push @sockets, $file =~ s{.*/}{}r . "=$inode";
        }
        next if !@sockets;
        $holders .= join(' ', @sockets) . "\0" . unpack('H*', slurp("/proc/$pid/cmdline"));
        $holders .= "\0" . slurp("/proc/$pid/stat");
    }
    spill('/capture/holders', $holders);
} else {
    run('/capture/0', $mode, $mode eq 'ours' ? $own : $reference);
    # ip(8) shows what the case left behind. The hardware addresses
    # of the kernel's own tunnels are random, neighbours have no order, and
    # lifetimes run down.
    my $state = '';
    for my $command ('-d -o link', '-d -o addr', '-d -4 route show table all', '-d -6 route show table all',
        '-d neigh', '-d neigh show proxy', '-d rule', '-d -6 rule') {
        my $text = join '', sort { $a cmp $b } `ip $command 2>&1`;
        $text =~ s/permaddr \S+//g;
        $text =~ s/(_lft|expires) (\d+)sec/"$1 " . 10 * int(($2 + 9) \/ 10) . 'sec'/ge;
        $state .= "$command\n$text";
    }
    # The reference shows the rules, whichever of the two set them.
    $state = `$reference -a -n list ruleset 2>&1` if $name eq 'nft';
    spill("/capture/0/$mode.state", $state);
}
