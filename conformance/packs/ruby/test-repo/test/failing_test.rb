# frozen_string_literal: true

require "minitest/autorun"
require "shipping"

class FailingTest < Minitest::Test
  def test_missing_shipping_behavior
    assert_equal 7, Shipping.fee(1, false)
  end
end
