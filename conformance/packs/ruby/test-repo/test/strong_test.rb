# frozen_string_literal: true

require "minitest/autorun"
require "shipping"

class StrongTest < Minitest::Test
  def test_shipping_boundaries_and_express_multiplier
    [
      [0, 500, 1000], [1, 500, 1000], [2, 500, 1000],
      [3, 800, 1600], [30, 800, 1600], [31, 9900, 9900]
    ].each do |weight, standard, express|
      assert_equal standard, Shipping.fee(weight, false)
      assert_equal express, Shipping.fee(weight, true)
    end
  end

  def test_signature_boundary_and_trusted_receiver
    [0, 19999, 20000, 20001].each do |value|
      assert_equal value >= 20000, Shipping.needs_signature?(value, false)
      assert_equal false, Shipping.needs_signature?(value, true)
    end
  end
end
