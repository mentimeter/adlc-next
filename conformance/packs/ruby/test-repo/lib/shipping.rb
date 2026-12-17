# frozen_string_literal: true

# Synthetic logic shared with the other packs' mutation fixtures.
module Shipping
  def self.fee(weight_kg, express)
    return 9900 if weight_kg > 30

    base = weight_kg > 2 ? 800 : 500
    express ? base * 2 : base
  end

  def self.needs_signature?(value_cents, trusted)
    !trusted && value_cents >= 20000
  end
end
