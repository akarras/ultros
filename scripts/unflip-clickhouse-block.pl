#!/usr/bin/env perl
# Undo one flipped bit in a DETACHED ClickHouse part file.
#
#   unflip-clickhouse-block.pl FILE HEADER_HEX BYTE BIT
#
# All four values come from the checksum exception; see "Repair a single
# flipped bit" in docs/clickhouse-recovery.md. The file is only written when
# the header occurs exactly once and the byte lies inside that block. Running it
# twice with the same arguments puts the damage back.
use strict;
use warnings;

die "usage: $0 FILE HEADER_HEX BYTE BIT\n" unless @ARGV == 4;
my ($file, $header_hex, $byte, $bit) = @ARGV;
die "HEADER_HEX must be 25 bytes of hex (16 checksum + 9 block header)\n"
    unless $header_hex =~ /\A[0-9a-fA-F]{50}\z/;
die "BYTE must be a number and BIT 0-7\n"
    unless $byte =~ /\A\d+\z/ && $bit =~ /\A[0-7]\z/;
die "refusing: $file is not under detached/\n" unless $file =~ m{/detached/};

my $header = pack("H*", $header_hex);
# The block header is method (1 byte), compressed size (u32), raw size (u32).
# The size counts the header but not the checksum, and so does BYTE.
my $size = unpack("x17 V", $header);
die "refusing: byte $byte is outside the $size-byte block\n" if $byte >= $size;

open(my $fh, "+<:raw", $file) or die "$file: $!\n";
my $data = do { local $/; <$fh> };
my $block = index($data, $header);
die "block header not found in $file\n" if $block < 0;
die "block header is not unique in $file\n" if index($data, $header, $block + 1) >= 0;

my $offset = $block + 16 + $byte;
die "refusing: $file ends inside the block\n" if $block + 16 + $size > length $data;
my $old = ord(substr($data, $offset, 1));
my $new = $old ^ (1 << $bit);
seek($fh, $offset, 0) or die "$file: $!\n";
print {$fh} chr($new) or die "$file: $!\n";
close($fh) or die "$file: $!\n";
printf "%s: offset %d: %02x -> %02x\n", $file, $offset, $old, $new;
