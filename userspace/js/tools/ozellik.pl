#!/usr/bin/perl
# src/ozellik.bin: `\p{...}` için Unicode özellik tabloları (Perl'in kendi
# Unicode verisinden). Kullanım: perl ozellik.pl > ../src/ozellik.bin
#
# Kayıt: ad uzunluğu, `tür|ad|takma ad…`, veri uzunluğu, veri. Veri, sırayla
# girilen ve çıkılan karakterler arasındaki farklardır (7 bitlik parçalar).
use strict; use warnings;
use Unicode::UCD qw(prop_values prop_value_aliases prop_aliases prop_invlist);
binmode STDOUT;
sub v { my $x = shift; my $o = ''; while ($x > 127) { $o .= chr($x & 127 | 128); $x >>= 7 } $o . chr($x) }
sub rec {
    my ($names, @l) = @_;
    push @l, 0x110000 if @l % 2;
    my ($p, $d) = (0, '');
    for (@l) { $d .= v($_ - $p); $p = $_ }
    print v(length $names), $names, v(length $d), $d;
}
sub names { my %s; join '|', grep { !$s{$_}++ } @_ }
for my $g (sort(prop_values('General_Category'))) {
    next if length $g != 2 || $g eq 'LC' || $g eq 'L&' || $g eq 'L_';
    rec(names('g', prop_value_aliases('gc', $g)), prop_invlist("gc=$g"));
}
for my $s (sort(prop_values('Script'))) {
    my @n = prop_value_aliases('sc', $s);
    next if !defined $n[0] || $n[0] =~ /^(Hrkt|Zzzz)$/;
    my @a = prop_invlist("sc=$s"); my @b = prop_invlist("scx=$s");
    rec(names('s', @n), @a);
    rec(names('x', @n), @b) if "@a" ne "@b";
}
for my $p (qw(ASCII_Hex_Digit Alphabetic Bidi_Control Bidi_Mirrored Case_Ignorable Cased Changes_When_Casefolded
    Changes_When_Casemapped Changes_When_Lowercased Changes_When_NFKC_Casefolded Changes_When_Titlecased
    Changes_When_Uppercased Dash Default_Ignorable_Code_Point Deprecated Diacritic Emoji Emoji_Component
    Emoji_Modifier Emoji_Modifier_Base Emoji_Presentation Extended_Pictographic Extender Grapheme_Base
    Grapheme_Extend Hex_Digit IDS_Binary_Operator IDS_Trinary_Operator ID_Continue ID_Start Ideographic
    Join_Control Logical_Order_Exception Lowercase Math Noncharacter_Code_Point Pattern_Syntax Pattern_White_Space
    Quotation_Mark Radical Regional_Indicator Sentence_Terminal Soft_Dotted Terminal_Punctuation Unified_Ideograph
    Uppercase Variation_Selector White_Space XID_Continue XID_Start)) {
    my @n = prop_aliases($p); my @l = prop_invlist($p);
    warn "yok: $p\n" unless @l;
    rec(names('b', @n), @l);
}
