use strict;
use warnings;
use ExtUtils::MakeMaker;

my $cargo_version = `cargo --version 2>&1`;
unless ($? == 0) {
    warn "cargo (https://rustup.rs) is required to build this distribution.\n";
    exit 0;
}

WriteMakefile(
    NAME             => 'LibPerlRs::Cover',
    VERSION_FROM     => 'lib/LibPerlRs/Cover.pm',
    ABSTRACT         => 'Fast code coverage that writes a Devel::Cover database',
    LICENSE          => 'perl_5',
    MIN_PERL_VERSION => '5.020',
    CONFIGURE_REQUIRES => { 'ExtUtils::MakeMaker' => '6.64' },
    TEST_REQUIRES      => { 'Test::More' => '0.88' },
    realclean          => { FILES => 'target' },
    META_MERGE         => {
        'meta-spec' => { version => 2 },
        resources   => {
            repository => {
                type => 'git',
                url  => 'https://github.com/hkoba/perl-LibPerlRs-Cover.git',
                web  => 'https://github.com/hkoba/perl-LibPerlRs-Cover',
            },
        },
    },
);

# Same recipe as libperl-rs/xs-demo-cpan: cargo builds the shared
# object, builder/cargo-build.pl puts it under blib/arch/auto/.
sub MY::postamble {
    return <<'MAKE';
RUST_XS = $(INST_ARCHAUTODIR)/$(BASEEXT).$(DLEXT)

pure_all :: $(RUST_XS)

$(RUST_XS) : $(INST_ARCHAUTODIR)$(DFSEP).exists FORCE
	$(FULLPERLRUN) builder/cargo-build.pl $(RUST_XS)
MAKE
}
