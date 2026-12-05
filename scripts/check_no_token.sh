#!/usr/bin/env bash
# Guard for live code (crates/, Cargo.toml, Cargo.lock). docs/ is design-only and excluded.
#
# Policy (owner, 2026-12-05):
#   ALLOWED: solo EST mining. The block subsidy goes only to the key that found
#            the block. Genesis burn stays unspendable. No operator output.
#   FORBIDDEN: an operator or company share, escrow, custody of someone else's
#              keys, a built-in exchange, or a foreign-chain payment rail.
# Comments are ignored.
set -euo pipefail
cd "$(dirname "$0")/.."
PAT='\b(premine|transfer_funds|atomic_swap|escrow|custody|monero|xmr)\b'
hits=$(grep -rniE "$PAT" --include='*.rs' --include='Cargo.toml' crates Cargo.toml \
  | sed -E 's#//.*$##' | grep -iE "^[^:]+:[0-9]+:.*$PAT" || true)
deps=$(grep -E '^name = "' Cargo.lock | grep -iE '^name = "(bitcoin|monero|ethers|web3|alloy|solana|bdk|secp256k1-zkp)"$' || true)
if [[ -n "$hits$deps" ]]; then echo "Forbidden operator/custody logic found:"; echo "$hits"; echo "$deps"; exit 1; fi
echo "OK: no operator share, escrow, custody, exchange rail or foreign-chain payment code."
